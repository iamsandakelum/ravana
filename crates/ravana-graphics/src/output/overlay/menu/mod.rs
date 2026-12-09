//! Ravana's settings menu, F4, a panel of the overlay's own kind at the
//! top in the middle of the picture: the pages in tabs across its top, the
//! rows of the page chosen under them, each a setting with its value and
//! when a change takes hold, or a fact, and under them what the row chosen
//! does. Typing searches every page. The runtime hands in the book of
//! settings the pages come from; Ravana's own pages, the panels shown and
//! what it knows of the game and the PC, follow them. The keys, the mouse
//! and the pads reach the menu as presses, put in a ring by the input's
//! thread and read on the overlay's, which owns the menu, changes a setting
//! through its book and draws the menu again only when it changed. Closed,
//! it costs nothing: no press is made and the overlay's thread does not
//! look.

mod look;
mod own;
mod presses;
mod side;
mod state;
mod text;

use std::fmt::Debug;
use std::sync::{Mutex, PoisonError};

pub(super) use side::Side;
pub use text::{TextAsk, ask_text, texting};

/// What the menu is told: a key, a pad's button, the pointer or the wheel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// One row up.
    Up,
    /// One row down.
    Down,
    /// The row's value one step back.
    Left,
    /// The row's value one step on.
    Right,
    /// A page of rows up.
    PageUp,
    /// A page of rows down.
    PageDown,
    /// The first row.
    Home,
    /// The last row.
    End,
    /// The row taken: its value one step on.
    Accept,
    /// The search left, or the menu closed.
    Back,
    /// The next page.
    NextPage,
    /// The page before.
    PreviousPage,
    /// The search's last letter taken off.
    Erase,
    /// The search opened for letters to type into.
    Search,
    /// A letter, figure or space typed.
    Letter(char),
    /// A character typed into a box of text, as the player's keyboard
    /// layout types it.
    Typed(char),
    /// The pointer moved to a place in the window: its left and top in
    /// 65,536ths of the window's width and height.
    Point(u16, u16),
    /// The primary button went down at a place in the window, as
    /// [`Press::Point`] gives it.
    Click(u16, u16),
    /// The wheel turned notches, away from the player positive.
    Wheel(i8),
}

/// When a change to a row's value takes hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applies {
    /// At once.
    Now,
    /// At the frame reset the game asks for, which makes its renderer's
    /// targets again.
    Reset,
    /// At the next start.
    NextStart,
    /// Never from here: the value is fixed, for the reason given, such as
    /// the switch that sets it.
    Fixed(String),
    /// Not in this build yet: the value shows as the file holds it.
    NotYet,
    /// A fact to read, not a setting.
    Fact,
    /// The title of the rows under it, as a group's in a long page: never
    /// chosen, the arrows passing over it.
    Heading,
}

impl Applies {
    /// Whether a row of it can be changed from the menu.
    #[must_use]
    pub const fn steps(&self) -> bool {
        matches!(self, Self::Now | Self::Reset | Self::NextStart)
    }

    /// Whether a row of it is a heading.
    #[must_use]
    pub const fn heading(&self) -> bool {
        matches!(self, Self::Heading)
    }
}

/// A row of a page: a setting or a fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The name the book knows it by.
    pub key: String,
    /// Its name on the page.
    pub label: String,
    /// Its value.
    pub value: String,
    /// A quiet note on the value, such as what it comes to on this PC,
    /// shown at the foot while the row is chosen.
    pub note: String,
    /// A quiet word shown before the value, such as that it is the
    /// console's; empty for none.
    pub mark: String,
    /// What it does, in a sentence or two.
    pub about: String,
    /// When a change takes hold.
    pub applies: Applies,
}

/// A page of the menu: its title and rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The title on its tab.
    pub title: String,
    /// The rows, top to bottom.
    pub rows: Vec<Row>,
}

/// What came of a change asked of a book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The value changed; a line saying to what and when it takes hold.
    Changed(String),
    /// The value could not change; a line saying why.
    Refused(String),
    /// Nothing changed, as at the end of the values.
    Same,
}

/// The settings the menu shows and changes, read and changed on the
/// overlay's thread.
pub trait Book: Send + Debug {
    /// The pages, in order, each with its rows as they read now.
    fn pages(&mut self) -> Vec<Page>;

    /// Moves the value of the row named `key` one step on, or back when
    /// `back`, and writes it where it is kept.
    fn step(&mut self, key: &str, back: bool) -> Outcome;
}

/// The book the runtime handed in, until the overlay's thread takes it.
static BOOK: Mutex<Option<Box<dyn Book>>> = Mutex::new(None);

/// The presses on their way to the overlay's thread.
pub(super) static PRESSES: presses::Ring = presses::Ring::new();

/// Hands the menu the book of settings its pages come from, ahead of
/// Ravana's own pages; a later book takes the place of an earlier one not
/// yet read.
pub fn set_book(book: Box<dyn Book>) {
    *BOOK.lock().unwrap_or_else(PoisonError::into_inner) = Some(book);
}

/// The book handed in since the last look, if any.
fn take_book() -> Option<Box<dyn Book>> {
    BOOK.lock().unwrap_or_else(PoisonError::into_inner).take()
}
