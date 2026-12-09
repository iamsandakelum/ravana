//! The overlay's thread's side of the menu. As the menu opens it takes
//! the book handed in, makes Ravana's own pages once and reads every page
//! afresh, the search and the pointer forgotten and presses left from
//! before let go; at each wake while it shows it reads the presses, finds
//! where a pointer's press lands from the layout last drawn and where the
//! menu's picture went, changes a row through the book it came from, reads
//! the pages again after a change, and closes the menu when asked. It
//! paints the menu with the panels' letters again only when it changed or
//! the output or the letters did, and says a drawing is owed until the
//! newest picture is handed to the presenter. While the game asks for text
//! it shows that box in place of the pages, and closing the menu then
//! backs out of it.

use std::sync::atomic::Ordering;
use std::time::Instant;

use ravana_sys::font::Letters;

use super::super::figures::Machine;
use super::super::paint::{Look, Picture, paint};
use super::super::sheets::Output;
use super::super::{MENU, SHOWING};
use super::look::{self, Layout};
use super::own::Own;
use super::presses::Taker;
use super::state::{Ask, Menu, Spot};
use super::text::TextBox;
use super::{Book, Outcome, PRESSES, Press, take_book};

/// The place of the book handed in among the menu's books.
const HANDED: usize = 0;

/// The place of Ravana's own pages among them.
const OWN: usize = 1;

/// The overlay's thread's side of the menu.
#[derive(Debug)]
pub(in super::super) struct Side {
    /// The menu.
    menu: Menu,
    /// The book handed in, once taken.
    book: Option<Box<dyn Book>>,
    /// Ravana's own pages, once made.
    own: Option<Own>,
    /// The reader of the presses.
    taker: Taker,
    /// Room for the presses read.
    presses: Vec<(Press, bool)>,
    /// What lies where on the menu as last painted, the output it was
    /// painted for, its letters' cell height and the most letters across
    /// it was given.
    painted: Option<(Layout, Output, u32, usize)>,
    /// Where the menu's picture went in the output.
    corner: Option<(u32, u32)>,
    /// Whether the menu showed at the last wake.
    open: bool,
    /// Whether its newest picture is not handed over yet.
    pending: bool,
    /// The box of text the game asks for, while it shows.
    text: Option<TextBox>,
}

impl Side {
    /// The side of a menu not opened yet, reading presses from the first.
    pub(in super::super) fn new() -> Self {
        Self {
            menu: Menu::default(),
            book: None,
            own: None,
            taker: Taker::from_start(),
            presses: Vec::new(),
            painted: None,
            corner: None,
            open: false,
            pending: false,
            text: None,
        }
    }

    /// Reads every book's pages into the menu.
    fn refresh(&mut self) {
        let mut pages = Vec::new();
        if let Some(book) = self.book.as_mut() {
            pages.extend(book.pages().into_iter().map(|page| (page, HANDED)));
        }
        if let Some(own) = self.own.as_mut() {
            pages.extend(own.pages().into_iter().map(|page| (page, OWN)));
        }
        self.menu.set_pages(pages);
    }

    /// Moves the row named `key` of book `book` one step on, or back when
    /// `back`.
    fn step(&mut self, book: usize, key: &str, back: bool) -> Outcome {
        let found: Option<&mut dyn Book> = match book {
            HANDED => self.book.as_deref_mut(),
            OWN => self.own.as_mut().map(|own| own as &mut dyn Book),
            _ => None,
        };
        found.map_or(Outcome::Same, |book| book.step(key, back))
    }

    /// Where a press at `x`, `y` of the window lands on the menu as last
    /// drawn into `output`.
    fn spot(&self, (x, y): (u16, u16), output: Option<Output>) -> Option<Spot> {
        let output = output?;
        let (layout, ..) = self.painted.as_ref()?;
        let (left, top) = self.corner?;
        let across = |at: u16, size: u32| {
            u32::try_from((u64::from(at) * u64::from(size)) >> 16).unwrap_or(0)
        };
        let point = (
            across(x, output.width).checked_sub(left)?,
            across(y, output.height).checked_sub(top)?,
        );
        layout.spot(point)
    }

    /// A wake at `now` while the menu shows, drawn into `output` when it
    /// is known, `machine` the PC Ravana's own pages tell of: the presses
    /// read and done; false when one closed the menu.
    pub(in super::super) fn wake(
        &mut self,
        machine: &Machine,
        output: Option<Output>,
        now: Instant,
    ) -> bool {
        if let Some(book) = take_book() {
            self.book = Some(book);
            self.refresh();
        }
        self.presses.clear();
        self.taker.take(&PRESSES, &mut self.presses);
        if self.text.is_none()
            && let Some(text_box) = TextBox::asked()
        {
            self.text = Some(text_box);
            self.presses.clear();
            self.open = true;
            self.painted = None;
        }
        if let Some(text_box) = self.text.as_mut() {
            let done = self.presses.iter().any(|&(press, _)| text_box.press(press));
            self.painted = None;
            if done {
                self.text = None;
                SHOWING.fetch_and(!MENU, Ordering::AcqRel);
                self.closed();
                return false;
            }
            return true;
        }
        if !self.open {
            self.open = true;
            self.presses.clear();
            self.own.get_or_insert_with(|| Own::new(machine));
            self.menu.opened();
            self.refresh();
        }
        let presses = std::mem::take(&mut self.presses);
        let mut open = true;
        for &(press, by_pad) in &presses {
            let spot = match press {
                Press::Point(x, y) | Press::Click(x, y) => self.spot((x, y), output),
                _ => None,
            };
            match self.menu.press(press, by_pad, spot, now) {
                Ask::Nothing => {}
                Ask::Step { book, key, back } => {
                    let outcome = self.step(book, &key, back);
                    if let Outcome::Changed(line) | Outcome::Refused(line) = &outcome {
                        tracing::info!(target: "host", key, "{line}");
                    }
                    self.menu.done(outcome, now);
                    self.refresh();
                }
                Ask::Close => {
                    SHOWING.fetch_and(!MENU, Ordering::AcqRel);
                    tracing::info!(target: "host", now = "hidden", "F4: the settings menu");
                    open = false;
                    break;
                }
            }
        }
        self.presses = presses;
        self.menu.expire(now);
        if !open {
            self.closed();
        }
        open
    }

    /// The menu was closed: what lay where is forgotten, and a box of text
    /// still showing is backed out of.
    pub(in super::super) fn closed(&mut self) {
        if let Some(text_box) = self.text.take() {
            text_box.answer(None);
        }
        self.open = false;
        self.painted = None;
        self.corner = None;
        self.pending = false;
    }

    /// The letters across the menu takes with all the room it wants.
    pub(in super::super) fn columns(&self) -> usize {
        self.text
            .as_ref()
            .map_or_else(|| look::columns(&self.menu), TextBox::columns)
    }

    /// Paints the menu for `output` with `letters` spaced as `look` says,
    /// `at` from the output's edges, at most `most` letters across, into
    /// `picture` when it changed or the output, the letters or the room
    /// did: the picture's width and height.
    pub(in super::super) fn paint(
        &mut self,
        output: Output,
        (letters, look): (&Letters, &Look),
        at: u32,
        most: usize,
        picture: &mut Picture,
    ) -> (u32, u32) {
        let height = letters.cell.1;
        if let Some(text_box) = &self.text {
            let fresh = self
                .painted
                .as_ref()
                .is_some_and(|(_, drawn_for, drawn_at, room)| {
                    *drawn_for == output && *drawn_at == height && *room == most
                });
            if !fresh {
                paint(
                    &text_box.panel(most.min(text_box.columns())),
                    letters,
                    look,
                    picture,
                );
                self.painted = Some((Layout::default(), output, height, most));
                self.pending = true;
            }
            return (picture.width, picture.height);
        }
        let fresh = self
            .painted
            .as_ref()
            .is_some_and(|(_, drawn_for, drawn_at, room)| {
                *drawn_for == output && *drawn_at == height && *room == most
            });
        if self.menu.dirty() || !fresh {
            let shape = look::shape(&self.menu, most);
            let fits = look::rows_fit(look, output.height, at, shape);
            self.menu.fit(fits);
            let layout = look::draw(&self.menu, (shape, fits), letters, look, picture);
            self.painted = Some((layout, output, height, most));
            self.menu.drawn();
            self.pending = true;
        }
        (picture.width, picture.height)
    }

    /// The menu's picture went to `corner` of the output.
    pub(in super::super) const fn placed(&mut self, corner: (u32, u32)) {
        self.corner = Some(corner);
    }

    /// The menu's newest picture was handed to the presenter.
    pub(in super::super) const fn handed(&mut self) {
        self.pending = false;
    }

    /// Whether a drawing is owed: the menu changed since it was painted,
    /// or its newest picture is not handed over yet.
    pub(in super::super) const fn owed(&self) -> bool {
        self.open
            && (self.menu.dirty()
                || self.pending
                || (self.text.is_some() && self.painted.is_none()))
    }
}
