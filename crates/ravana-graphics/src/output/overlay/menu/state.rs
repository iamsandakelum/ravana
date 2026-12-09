//! What the menu holds between presses: its pages and the book each came
//! from, the page chosen, the row chosen in the list and the first row
//! the list shows, the search typed, what the pointer is over, the line
//! the last change left and whether the last press came from a pad. A
//! press moves through it and asks the overlay's thread for what only it
//! can do: change a row through its book, or close the menu. With a search
//! typed the list holds the rows of every page whose name, page or words
//! hold it, whatever the case: those named so first, then those of a page
//! named so, then those whose words hold it. A heading is never chosen:
//! the arrows, the wheel and the pages pass over it, and a search leaves
//! headings out. The search line opens with the slash, a pad's Y or a
//! click on it; while it is open every letter types into it, Enter shuts
//! it keeping what it found and Esc clears it and shuts it. While it is
//! shut Q and E turn the page, as the key caps at the ends of the tabs say,
//! and other letters do nothing; a click on a key cap, the wheel over the
//! tabs and Tab turn the page whether it is open or not, leaving the
//! search.

use std::time::{Duration, Instant};

use super::{Outcome, Page, Press, Row};

/// How long the line a change leaves stays.
const LINE_STAYS: Duration = Duration::from_secs(4);

/// The most letters a search holds.
const MOST_SEARCHED: usize = 24;

/// The letters that turn the page back and on while no search is typed.
const TURNS: (char, char) = ('q', 'e');

/// Where a press lands on the menu as last drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Spot {
    /// A page's tab, by its place.
    Tab(usize),
    /// A key cap at an end of the tabs; true for the one turning back.
    Turn(bool),
    /// Elsewhere on the row of tabs.
    Strip,
    /// A row of the list, by its place in the list.
    Row(usize),
    /// The arrow before or after the chosen row's value, by the row's place
    /// in the list; true for the one before.
    Arrow(usize, bool),
    /// The search.
    Search,
    /// Elsewhere on the menu.
    Sheet,
}

/// What a press asks of the overlay's thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum Ask {
    /// Nothing more.
    Nothing,
    /// The row named `key` of book `book` one step on, or back when `back`.
    Step {
        /// The book the row came from, by its place.
        book: usize,
        /// The row's name.
        key: String,
        /// Whether one step back.
        back: bool,
    },
    /// The menu closed.
    Close,
}

/// A row's place: its page and its place on the page.
pub(in super::super) type Place = (usize, usize);

/// The menu between presses.
#[derive(Debug, Default)]
pub(in super::super) struct Menu {
    /// The pages, each with the book it came from.
    pages: Vec<(Page, usize)>,
    /// The page chosen.
    page: usize,
    /// The row chosen, by its place in the list.
    cursor: usize,
    /// The first row the list shows.
    top: usize,
    /// The search typed, small.
    search: String,
    /// Whether the search line is open, letters typing into it.
    typing: bool,
    /// What the pointer is over.
    hover: Option<Spot>,
    /// The line the last change left, and when.
    line: Option<(Outcome, Instant)>,
    /// Whether the last press came from a pad.
    by_pad: bool,
    /// How many rows the list shows at once.
    fits: usize,
    /// Whether it changed since it was last drawn.
    dirty: bool,
}

impl Menu {
    /// Takes `pages`, each with the book it came from, keeping the page
    /// and row chosen where they still are.
    pub(in super::super) fn set_pages(&mut self, pages: Vec<(Page, usize)>) {
        self.pages = pages;
        self.page = self.page.min(self.pages.len().saturating_sub(1));
        let last = self.list().len().saturating_sub(1);
        self.cursor = self
            .nearest(self.cursor.min(last), true)
            .or_else(|| self.nearest(self.cursor.min(last), false))
            .unwrap_or(0);
        self.keep_in_view();
        self.dirty = true;
    }

    /// Whether the row at `at` in the list can be chosen: any but a
    /// heading.
    fn choosable(&self, list: &[Place], at: usize) -> bool {
        list.get(at)
            .and_then(|&place| self.row(place))
            .is_some_and(|row| !row.applies.heading())
    }

    /// The nearest row of the list that can be chosen from `from` on, or
    /// back from it when not `forward`, `from` included.
    fn nearest(&self, from: usize, forward: bool) -> Option<usize> {
        let list = self.list();
        if forward {
            (from..list.len()).find(|&at| self.choosable(&list, at))
        } else {
            (0..=from.min(list.len().checked_sub(1)?))
                .rev()
                .find(|&at| self.choosable(&list, at))
        }
    }

    /// The heading a row of a page at `place` falls under: the nearest
    /// heading above it on its page.
    pub(in super::super) fn heading_of(&self, (page, index): Place) -> Option<&str> {
        let rows = &self.pages.get(page)?.0.rows;
        rows.get(..index)?
            .iter()
            .rev()
            .find(|row| row.applies.heading())
            .map(|row| row.label.as_str())
    }

    /// The menu opened again: the search and the pointer forgotten.
    pub(in super::super) fn opened(&mut self) {
        self.search.clear();
        self.typing = false;
        self.hover = None;
        self.line = None;
        self.dirty = true;
    }

    /// The pages, each with the book it came from.
    pub(in super::super) fn pages(&self) -> &[(Page, usize)] {
        &self.pages
    }

    /// The page chosen.
    pub(in super::super) const fn page(&self) -> usize {
        self.page
    }

    /// The search typed, when one is.
    pub(in super::super) fn searching(&self) -> Option<&str> {
        (!self.search.is_empty()).then_some(self.search.as_str())
    }

    /// Whether the search line is open, letters typing into it.
    pub(in super::super) const fn typing(&self) -> bool {
        self.typing
    }

    /// The row chosen, by its place in the list.
    pub(in super::super) const fn cursor(&self) -> usize {
        self.cursor
    }

    /// The first row the list shows.
    pub(in super::super) const fn top(&self) -> usize {
        self.top
    }

    /// What the pointer is over.
    pub(in super::super) const fn hover(&self) -> Option<Spot> {
        self.hover
    }

    /// Whether the last press came from a pad.
    pub(in super::super) const fn by_pad(&self) -> bool {
        self.by_pad
    }

    /// The line the last change left, while it stays.
    pub(in super::super) fn line(&self) -> Option<&Outcome> {
        self.line.as_ref().map(|(outcome, _)| outcome)
    }

    /// Whether it changed since it was last drawn.
    pub(in super::super) const fn dirty(&self) -> bool {
        self.dirty
    }

    /// It was drawn.
    pub(in super::super) const fn drawn(&mut self) {
        self.dirty = false;
    }

    /// The row at `place`.
    pub(in super::super) fn row(&self, (page, index): Place) -> Option<&Row> {
        self.pages.get(page)?.0.rows.get(index)
    }

    /// The rows the list holds: the page's, or with a search typed those of
    /// every page that hold it, by their names first, then their pages',
    /// then their words.
    pub(in super::super) fn list(&self) -> Vec<Place> {
        if self.search.is_empty() {
            let count = self
                .pages
                .get(self.page)
                .map_or(0, |(page, _)| page.rows.len());
            return (0..count).map(|index| (self.page, index)).collect();
        }
        let wanted = self.search.as_str();
        let holds = |text: &str| text.to_lowercase().contains(wanted);
        let mut found: Vec<(u8, Place)> = self
            .pages
            .iter()
            .enumerate()
            .flat_map(|(at, (page, _))| {
                let titled = holds(&page.title);
                page.rows
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, row)| {
                        if row.applies.heading() {
                            return None;
                        }
                        let rank = if holds(&row.label) {
                            0
                        } else if titled {
                            1
                        } else if holds(&row.about) {
                            2
                        } else {
                            return None;
                        };
                        Some((rank, (at, index)))
                    })
            })
            .collect();
        found.sort_by_key(|&(rank, _)| rank);
        found.into_iter().map(|(_, place)| place).collect()
    }

    /// The row chosen, with its place.
    pub(in super::super) fn chosen(&self) -> Option<(Place, &Row)> {
        let place = *self.list().get(self.cursor)?;
        Some((place, self.row(place)?))
    }

    /// Shows `fits` rows of the list at once, the chosen one among them.
    pub(in super::super) fn fit(&mut self, fits: usize) {
        self.fits = fits.max(1);
        self.keep_in_view();
    }

    /// Moves the list so the chosen row shows, and the heading just above
    /// it when it is the first row shown.
    fn keep_in_view(&mut self) {
        let fits = self.fits.max(1);
        let list = self.list();
        let above = self.cursor.checked_sub(1).filter(|&at| {
            list.get(at)
                .and_then(|&place| self.row(place))
                .is_some_and(|row| row.applies.heading())
        });
        let first = above.unwrap_or(self.cursor);
        if first < self.top {
            self.top = first;
        } else if self.cursor >= self.top + fits {
            self.top = self.cursor + 1 - fits;
        }
        self.top = self.top.min(list.len().saturating_sub(fits));
    }

    /// Chooses the row `steps` from the chosen one, passing over headings,
    /// going round from one end to the other when `round`, else stopping
    /// at the ends.
    fn move_by(&mut self, steps: isize, round: bool) {
        let count = self.list().len();
        if count == 0 || steps == 0 {
            return;
        }
        let forward = steps > 0;
        let target = if round && steps.unsigned_abs() == 1 {
            if forward {
                (self.cursor + 1 < count)
                    .then(|| self.nearest(self.cursor + 1, true))
                    .flatten()
                    .or_else(|| self.nearest(0, true))
            } else {
                self.cursor
                    .checked_sub(1)
                    .and_then(|before| self.nearest(before, false))
                    .or_else(|| self.nearest(count - 1, false))
            }
        } else {
            let wide = isize::try_from(count).unwrap_or(isize::MAX);
            let at = (isize::try_from(self.cursor)
                .unwrap_or(0)
                .saturating_add(steps))
            .clamp(0, wide - 1);
            let at = usize::try_from(at).unwrap_or(0);
            self.nearest(at, forward)
                .or_else(|| self.nearest(at, !forward))
        };
        if let Some(to) = target {
            self.choose(to);
        }
    }

    /// Chooses the row at `place` in the list.
    fn choose(&mut self, place: usize) {
        if place != self.cursor {
            self.cursor = place;
            self.keep_in_view();
            self.dirty = true;
        }
    }

    /// Turns to the page `steps` from the chosen one, going round, the
    /// search left.
    fn turn(&mut self, steps: isize) {
        let count = isize::try_from(self.pages.len()).unwrap_or(0);
        if count == 0 {
            return;
        }
        let at = isize::try_from(self.page).unwrap_or(0) + steps;
        self.open_page(usize::try_from(at.rem_euclid(count)).unwrap_or(0));
    }

    /// Opens the page at `page`, its first row that can be chosen chosen,
    /// the search left.
    fn open_page(&mut self, page: usize) {
        self.search.clear();
        self.typing = false;
        self.page = page;
        self.top = 0;
        self.cursor = self.nearest(0, true).unwrap_or(0);
        self.keep_in_view();
        self.dirty = true;
    }

    /// Asks for the chosen row one step on, or back when `back`; a row
    /// that cannot change leaves a line saying why.
    fn step(&mut self, back: bool, now: Instant) -> Ask {
        let Some(((page, _), row)) = self.chosen() else {
            return Ask::Nothing;
        };
        if row.applies.steps() {
            let book = self.pages.get(page).map_or(0, |(_, book)| *book);
            return Ask::Step {
                book,
                key: row.key.clone(),
                back,
            };
        }
        let why = match &row.applies {
            super::Applies::Fixed(why) => format!("{} is fixed: {why}.", row.label),
            super::Applies::NotYet => format!("{} is not in this build yet.", row.label),
            _ => return Ask::Nothing,
        };
        self.done(Outcome::Refused(why), now);
        Ask::Nothing
    }

    /// Notes what came of a change at `now`.
    pub(in super::super) fn done(&mut self, outcome: Outcome, now: Instant) {
        if outcome != Outcome::Same {
            self.line = Some((outcome, now));
            self.dirty = true;
        }
    }

    /// Lets the line of the last change go once it has stayed long enough
    /// at `now`.
    pub(in super::super) fn expire(&mut self, now: Instant) {
        if self
            .line
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= LINE_STAYS)
        {
            self.line = None;
            self.dirty = true;
        }
    }

    /// Takes `press`, made by a pad when `by_pad`, at `now`, landing on
    /// `spot` of the menu as last drawn when it points; what it asks of
    /// the overlay's thread.
    pub(in super::super) fn press(
        &mut self,
        press: Press,
        by_pad: bool,
        spot: Option<Spot>,
        now: Instant,
    ) -> Ask {
        if by_pad != self.by_pad {
            self.by_pad = by_pad;
            self.dirty = true;
        }
        let page = isize::try_from(self.fits.max(1)).unwrap_or(1);
        match press {
            Press::Up => self.move_by(-1, true),
            Press::Down => self.move_by(1, true),
            Press::PageUp => self.move_by(-page, false),
            Press::PageDown => self.move_by(page, false),
            Press::Home => self.move_by(isize::MIN / 2, false),
            Press::End => self.move_by(isize::MAX / 2, false),
            Press::Left => return self.step(true, now),
            Press::Accept if self.typing => self.shut_line(),
            Press::Right | Press::Accept => return self.step(false, now),
            Press::NextPage => self.turn(1),
            Press::PreviousPage => self.turn(-1),
            Press::Search => self.open_line(),
            Press::Back if self.typing => {
                self.shut_line();
                self.type_into(None);
            }
            Press::Back if self.search.is_empty() => return Ask::Close,
            Press::Back => self.type_into(None),
            Press::Erase if self.typing => {
                let mut kept = self.search.clone();
                kept.pop();
                self.type_into(Some(kept));
            }
            Press::Erase => {}
            Press::Letter(letter) | Press::Typed(letter) => self.letter(letter),
            Press::Point(..) => {
                let spot = spot.filter(|spot| match spot {
                    Spot::Row(at) | Spot::Arrow(at, _) => self.choosable(&self.list(), *at),
                    _ => true,
                });
                if spot != self.hover {
                    self.hover = spot;
                    self.dirty = true;
                }
            }
            Press::Click(..) => return self.click(spot, now),
            Press::Wheel(turn) => {
                if matches!(self.hover, Some(Spot::Tab(_) | Spot::Turn(_) | Spot::Strip)) {
                    self.turn(-isize::from(turn));
                } else {
                    self.move_by(-isize::from(turn), false);
                }
            }
        }
        Ask::Nothing
    }

    /// `letter` typed: with the search line open, any letter, figure or
    /// space but a leading space goes into the search; with it shut, Q
    /// turns the page back, E on and anything else does nothing.
    fn letter(&mut self, letter: char) {
        let small = letter.to_ascii_lowercase();
        if !self.typing {
            if small == TURNS.0 {
                self.turn(-1);
            } else if small == TURNS.1 {
                self.turn(1);
            }
        } else if self.search.chars().count() < MOST_SEARCHED
            && (letter != ' ' || !self.search.is_empty())
        {
            let mut typed = self.search.clone();
            typed.push(small);
            self.type_into(Some(typed));
        }
    }

    /// Opens the search line, what it holds kept.
    const fn open_line(&mut self) {
        if !self.typing {
            self.typing = true;
            self.dirty = true;
        }
    }

    /// Shuts the search line, what it found kept.
    const fn shut_line(&mut self) {
        self.typing = false;
        self.dirty = true;
    }

    /// Sets the search to `search`, none clearing it, the list's first row
    /// that can be chosen chosen.
    fn type_into(&mut self, search: Option<String>) {
        self.search = search.unwrap_or_default();
        self.top = 0;
        self.cursor = self.nearest(0, true).unwrap_or(0);
        self.keep_in_view();
        self.dirty = true;
    }

    /// A click landing on `spot` at `now`: a tab opens its page, a key cap
    /// turns the page, the search line opens, a row is chosen, an arrow
    /// steps its row's value.
    fn click(&mut self, spot: Option<Spot>, now: Instant) -> Ask {
        match spot {
            Some(Spot::Tab(page)) if page < self.pages.len() => self.open_page(page),
            Some(Spot::Turn(back)) => self.turn(if back { -1 } else { 1 }),
            Some(Spot::Search) => self.open_line(),
            Some(Spot::Row(place)) if self.choosable(&self.list(), place) => self.choose(place),
            Some(Spot::Arrow(place, back)) if self.choosable(&self.list(), place) => {
                self.choose(place);
                return self.step(back, now);
            }
            _ => {}
        }
        Ask::Nothing
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Ask, Menu, Spot};
    use crate::output::overlay::menu::{Applies, Outcome, Page, Press, Row};

    /// A row named `key` that applies as `applies`.
    fn row(key: &str, label: &str, applies: Applies) -> Row {
        Row {
            key: key.to_owned(),
            label: label.to_owned(),
            value: String::from("on"),
            note: String::new(),
            mark: String::new(),
            about: format!("What {label} does."),
            applies,
        }
    }

    /// A menu of two pages, the first from book 0 and the second from book
    /// 1, showing three rows at once.
    fn menu() -> Menu {
        let display = Page {
            title: String::from("Display"),
            rows: vec![
                row("frame_rate", "Frame rate", Applies::NextStart),
                row("display", "Display", Applies::NextStart),
                row(
                    "output",
                    "Output",
                    Applies::Fixed(String::from("RAVANA_OUTPUT sets it")),
                ),
                row("textures", "Textures", Applies::NotYet),
                row("upscaling", "Upscaling", Applies::Now),
            ],
        };
        let about = Page {
            title: String::from("About"),
            rows: vec![row("card", "Graphics card", Applies::Fact)],
        };
        let mut menu = Menu::default();
        menu.set_pages(vec![(display, 0), (about, 1)]);
        menu.fit(3);
        menu
    }

    /// The arrows move the chosen row, going round at the ends; Page Up and
    /// Down move by the rows shown and stop at the ends, Home and End go to
    /// them; the list follows the chosen row.
    #[test]
    fn moves_through_the_rows() {
        let mut menu = menu();
        let now = Instant::now();
        assert_eq!(menu.press(Press::Up, false, None, now), Ask::Nothing);
        assert_eq!((menu.cursor(), menu.top()), (4, 2));
        menu.press(Press::Down, false, None, now);
        assert_eq!((menu.cursor(), menu.top()), (0, 0));
        menu.press(Press::PageDown, false, None, now);
        assert_eq!((menu.cursor(), menu.top()), (3, 1));
        menu.press(Press::PageDown, false, None, now);
        assert_eq!(menu.cursor(), 4);
        menu.press(Press::Home, false, None, now);
        assert_eq!((menu.cursor(), menu.top()), (0, 0));
        menu.press(Press::End, false, None, now);
        assert_eq!((menu.cursor(), menu.top()), (4, 2));
        menu.press(Press::Wheel(2), false, None, now);
        assert_eq!(menu.cursor(), 2);
    }

    /// Left and right ask for the chosen row's value a step back or on
    /// from its book; Enter steps on; a fixed row or one not in this build
    /// leaves a line saying why and asks nothing.
    #[test]
    fn steps_values_through_their_books() {
        let mut menu = menu();
        let now = Instant::now();
        assert_eq!(
            menu.press(Press::Right, false, None, now),
            Ask::Step {
                book: 0,
                key: String::from("frame_rate"),
                back: false
            }
        );
        assert_eq!(
            menu.press(Press::Left, true, None, now),
            Ask::Step {
                book: 0,
                key: String::from("frame_rate"),
                back: true
            }
        );
        assert!(menu.by_pad());
        menu.press(Press::Down, false, None, now);
        menu.press(Press::Down, false, None, now);
        assert_eq!(menu.press(Press::Accept, false, None, now), Ask::Nothing);
        assert!(
            matches!(menu.line(), Some(Outcome::Refused(why)) if why.contains("RAVANA_OUTPUT")),
            "{:?}",
            menu.line()
        );
        menu.press(Press::Down, false, None, now);
        menu.press(Press::Right, false, None, now);
        assert!(
            matches!(menu.line(), Some(Outcome::Refused(why)) if why.contains("not in this build"))
        );
        menu.expire(now + Duration::from_secs(5));
        assert_eq!(menu.line(), None);
        menu.done(Outcome::Changed(String::from("Upscaling: DLSS")), now);
        assert!(menu.line().is_some());
        menu.done(Outcome::Same, now + Duration::from_secs(1));
        assert_eq!(
            menu.line(),
            Some(&Outcome::Changed(String::from("Upscaling: DLSS")))
        );
    }

    /// Tab and the shoulders turn the pages, going round; Esc closes the
    /// menu, or first leaves a search.
    #[test]
    fn turns_pages_and_closes() {
        let mut menu = menu();
        let now = Instant::now();
        menu.press(Press::Down, false, None, now);
        menu.press(Press::NextPage, false, None, now);
        assert_eq!((menu.page(), menu.cursor()), (1, 0));
        menu.press(Press::NextPage, false, None, now);
        assert_eq!(menu.page(), 0);
        menu.press(Press::PreviousPage, false, None, now);
        assert_eq!(menu.page(), 1);
        assert_eq!(menu.press(Press::Back, false, None, now), Ask::Close);
        menu.press(Press::Search, false, None, now);
        menu.press(Press::Letter('f'), false, None, now);
        assert_eq!(menu.press(Press::Back, false, None, now), Ask::Nothing);
        assert_eq!(menu.searching(), None);
    }

    /// Q and E turn the page while the search line is shut, in either
    /// case, other letters doing nothing, and type into it once it is open;
    /// a click on a key cap turns the page, and the wheel turns it while
    /// the pointer is over the tabs, moving the rows elsewhere.
    #[test]
    fn turns_pages_by_keys_caps_and_the_wheel() {
        let mut menu = menu();
        let now = Instant::now();
        menu.press(Press::Letter('e'), false, None, now);
        assert_eq!(menu.page(), 1);
        menu.press(Press::Letter('Q'), false, None, now);
        assert_eq!(menu.page(), 0);
        menu.press(Press::Letter('q'), false, None, now);
        assert_eq!(menu.page(), 1, "round");
        menu.press(Press::Letter('r'), false, None, now);
        assert_eq!((menu.page(), menu.searching()), (1, None), "ignored");
        menu.press(Press::Search, false, None, now);
        menu.press(Press::Letter('r'), false, None, now);
        menu.press(Press::Letter('e'), false, None, now);
        assert_eq!((menu.page(), menu.searching()), (1, Some("re")));
        menu.press(Press::Back, false, None, now);
        menu.press(Press::Click(1, 1), false, Some(Spot::Turn(false)), now);
        assert_eq!(menu.page(), 0);
        menu.press(Press::Click(1, 1), false, Some(Spot::Turn(true)), now);
        assert_eq!(menu.page(), 1);
        menu.press(Press::Point(1, 1), false, Some(Spot::Strip), now);
        menu.press(Press::Wheel(-1), false, None, now);
        assert_eq!(menu.page(), 0, "the wheel toward the player turns on");
        menu.press(Press::Point(1, 1), false, Some(Spot::Row(1)), now);
        menu.press(Press::Wheel(-1), false, None, now);
        assert_eq!(
            (menu.page(), menu.cursor()),
            (0, 1),
            "over the rows it moves them"
        );
    }

    /// Typing into the open search line searches every page by a row's
    /// name, its page or its words, whatever the case; Backspace takes the
    /// last letter off; a space never starts a search.
    #[test]
    fn searches_every_page() {
        let mut menu = menu();
        let now = Instant::now();
        menu.press(Press::Search, false, None, now);
        menu.press(Press::Letter(' '), false, None, now);
        assert_eq!(menu.searching(), None);
        for letter in "CARD".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        assert_eq!(menu.searching(), Some("card"));
        assert_eq!(menu.list(), [(1, 0)]);
        assert_eq!(menu.chosen().map(|(_, row)| row.key.as_str()), Some("card"));
        for _ in 0..4 {
            menu.press(Press::Erase, false, None, now);
        }
        assert_eq!(menu.searching(), None);
        for letter in "display".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        assert_eq!(menu.list().len(), 5, "the page's title holds it");
        menu.press(Press::Letter('x'), false, None, now);
        assert_eq!(menu.list(), Vec::new());
        menu.press(Press::Back, false, None, now);
        menu.press(Press::Search, false, None, now);
        for letter in "out".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        assert_eq!(menu.list(), [(0, 2), (1, 0)], "the name, then the page");
        assert_eq!(menu.press(Press::Right, false, None, now), Ask::Nothing);
    }

    /// The pointer marks what it is over; a click on a tab opens its page,
    /// on a row chooses it, on an arrow steps its row.
    #[test]
    fn points_and_clicks() {
        let mut menu = menu();
        let now = Instant::now();
        menu.drawn();
        menu.press(Press::Point(1, 1), false, Some(Spot::Row(2)), now);
        assert_eq!(menu.hover(), Some(Spot::Row(2)));
        assert!(menu.dirty());
        menu.drawn();
        menu.press(Press::Point(2, 1), false, Some(Spot::Row(2)), now);
        assert!(!menu.dirty());
        menu.press(Press::Click(1, 1), false, Some(Spot::Row(1)), now);
        assert_eq!(menu.cursor(), 1);
        assert_eq!(
            menu.press(Press::Click(1, 1), false, Some(Spot::Arrow(0, true)), now),
            Ask::Step {
                book: 0,
                key: String::from("frame_rate"),
                back: true
            }
        );
        menu.press(Press::Click(1, 1), false, Some(Spot::Tab(1)), now);
        assert_eq!(menu.page(), 1);
        menu.press(Press::Click(1, 1), false, Some(Spot::Tab(7)), now);
        assert_eq!(menu.page(), 1);
    }

    /// A page with headings: the arrows, Home, End and the pages pass over
    /// them, the list showing a heading above its first row; a click on
    /// one chooses nothing; a search leaves them out and tells a row's
    /// heading.
    #[test]
    fn passes_over_headings() {
        let heading = |label: &str| Row {
            applies: Applies::Heading,
            ..row(label, label, Applies::Fact)
        };
        let game = Page {
            title: String::from("Game"),
            rows: vec![
                heading("Shadows"),
                row("sun", "Sun shadows", Applies::NextStart),
                row("local", "Local shadows", Applies::NextStart),
                heading("Water"),
                row("water", "Water", Applies::NextStart),
            ],
        };
        let mut menu = Menu::default();
        menu.set_pages(vec![(game, 0)]);
        menu.fit(3);
        let now = Instant::now();
        assert_eq!(menu.cursor(), 1, "the first row that can be chosen");
        menu.press(Press::Down, false, None, now);
        menu.press(Press::Down, false, None, now);
        assert_eq!(menu.cursor(), 4, "over the heading");
        menu.press(Press::Down, false, None, now);
        assert_eq!(menu.cursor(), 1, "round, over the first heading");
        menu.press(Press::Up, false, None, now);
        assert_eq!(menu.cursor(), 4);
        menu.press(Press::Up, false, None, now);
        assert_eq!(menu.cursor(), 2);
        menu.press(Press::Home, false, None, now);
        assert_eq!(
            (menu.cursor(), menu.top()),
            (1, 0),
            "its heading shows above it"
        );
        menu.press(Press::End, false, None, now);
        assert_eq!(menu.cursor(), 4);
        menu.press(Press::Click(1, 1), false, Some(Spot::Row(3)), now);
        assert_eq!(menu.cursor(), 4, "a heading is never chosen");
        menu.press(Press::Point(1, 1), false, Some(Spot::Row(0)), now);
        assert_eq!(menu.hover(), None);
        assert_eq!(menu.heading_of((0, 4)), Some("Water"));
        assert_eq!(menu.heading_of((0, 1)), Some("Shadows"));
        menu.press(Press::Search, false, None, now);
        for letter in "shadows".chars() {
            menu.press(Press::Letter(letter), false, None, now);
        }
        assert_eq!(menu.list(), [(0, 1), (0, 2)], "no heading among the found");
    }

    /// The search line opens with the slash or a click on it; while it is
    /// open every letter types into it, Q and E too, and Tab still turns
    /// the page, leaving the search; Enter shuts it keeping what it found,
    /// the slash opening it again on the same; Esc clears and shuts it, and
    /// with a search kept clears that before closing the menu; with it shut
    /// letters other than Q and E do nothing.
    #[test]
    fn opens_and_shuts_the_search_line() {
        let mut menu = menu();
        let now = Instant::now();
        let typed = |menu: &mut Menu, letters: &str| {
            for letter in letters.chars() {
                menu.press(Press::Letter(letter), false, None, now);
            }
        };
        typed(&mut menu, "o");
        assert_eq!(
            (menu.searching(), menu.page(), menu.typing()),
            (None, 0, false)
        );
        menu.press(Press::Search, false, None, now);
        assert!(menu.typing());
        typed(&mut menu, "eq");
        assert_eq!(menu.searching(), Some("eq"));
        menu.press(Press::Erase, false, None, now);
        menu.press(Press::Erase, false, None, now);
        typed(&mut menu, "out");
        assert_eq!(menu.press(Press::Accept, false, None, now), Ask::Nothing);
        assert_eq!(
            (menu.searching(), menu.typing()),
            (Some("out"), false),
            "Enter keeps what it found"
        );
        typed(&mut menu, "e");
        assert_eq!(
            (menu.page(), menu.searching()),
            (1, None),
            "E turns the page"
        );
        menu.press(Press::Click(1, 1), false, Some(Spot::Search), now);
        assert!(menu.typing());
        typed(&mut menu, "c");
        menu.press(Press::NextPage, false, None, now);
        assert_eq!(
            (menu.page(), menu.searching(), menu.typing()),
            (0, None, false),
            "Tab turns the page"
        );
        menu.press(Press::Search, false, None, now);
        typed(&mut menu, "c");
        menu.press(Press::Accept, false, None, now);
        menu.press(Press::Search, false, None, now);
        assert_eq!((menu.searching(), menu.typing()), (Some("c"), true));
        assert_eq!(menu.press(Press::Back, false, None, now), Ask::Nothing);
        assert_eq!(
            (menu.searching(), menu.typing()),
            (None, false),
            "Esc clears it"
        );
        menu.press(Press::Search, false, None, now);
        typed(&mut menu, "c");
        menu.press(Press::Accept, false, None, now);
        assert_eq!(menu.press(Press::Back, false, None, now), Ask::Nothing);
        assert_eq!(menu.searching(), None, "a search kept goes first");
        assert_eq!(menu.press(Press::Back, false, None, now), Ask::Close);
    }

    /// New pages keep the page and row chosen where they still are.
    #[test]
    fn keeps_its_place_in_new_pages() {
        let mut menu = menu();
        let now = Instant::now();
        menu.press(Press::End, false, None, now);
        let shorter = Page {
            title: String::from("Display"),
            rows: vec![row("frame_rate", "Frame rate", Applies::NextStart)],
        };
        menu.set_pages(vec![(shorter, 0)]);
        assert_eq!((menu.page(), menu.cursor(), menu.top()), (0, 0, 0));
    }
}
