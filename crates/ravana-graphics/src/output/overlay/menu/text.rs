//! Text the game asks the player for, typed into a box in the menu's look
//! over the picture: the game's title for it, what it says of the text,
//! the text typed with a cursor, a password's hidden, how many letters it
//! takes, and the keys. The thread asking waits while the overlay's thread
//! shows the box, and gets the text when Enter takes it, or none when Esc
//! or closing the menu backs out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use super::super::panel::{DIM, GOLD, LABEL, Line, Panel, VALUE, span, typed};
use super::Press;

/// The fewest letters across the box.
const LEAST_COLUMNS: usize = 36;

/// The most letters across the box.
const MOST_COLUMNS: usize = 64;

/// The most lines of the game's description the box shows.
const DESCRIPTION_LINES: usize = 3;

/// A text the game asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextAsk {
    /// The box's title.
    pub title: String,
    /// What the game says of the text.
    pub description: String,
    /// The text the box starts with.
    pub suggestion: String,
    /// The most characters it takes.
    pub longest: usize,
    /// Whether the text is a password, shown hidden.
    pub secret: bool,
}

/// Where an answer goes: none yet, then the text, or none for backing out.
type Answer = Arc<(Mutex<Option<Option<String>>>, Condvar)>;

/// The text asked for and not shown yet, with where its answer goes.
static ASKED: Mutex<Option<(TextAsk, Answer)>> = Mutex::new(None);

/// Whether a box shows or waits to.
static TEXTING: AtomicBool = AtomicBool::new(false);

/// Asks the player for `ask`'s text in a box over the picture and waits
/// for the answer: the text Enter takes, or none when the player backs
/// out; the suggestion when no panel can show. Called on a thread that
/// may wait, never the game's own.
pub fn ask_text(ask: TextAsk) -> Option<String> {
    if !super::super::can_show() {
        return Some(ask.suggestion);
    }
    let answer: Answer = Arc::new((Mutex::new(None), Condvar::new()));
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some((ask, Arc::clone(&answer)));
    TEXTING.store(true, Ordering::Release);
    super::super::open_for_text();
    let (slot, ready) = &*answer;
    let mut given = slot.lock().unwrap_or_else(PoisonError::into_inner);
    while given.is_none() {
        given = ready.wait(given).unwrap_or_else(PoisonError::into_inner);
    }
    given.take().flatten()
}

/// Whether a box for text shows or waits to: the input then sends the
/// characters keys type.
pub fn texting() -> bool {
    TEXTING.load(Ordering::Acquire)
}

/// A box shown: what was asked, the text typed and where its answer goes.
#[derive(Debug)]
pub(super) struct TextBox {
    /// What was asked.
    ask: TextAsk,
    /// The text typed.
    text: String,
    /// Where the answer goes.
    answer: Answer,
}

impl TextBox {
    /// The box of the text asked for, when one waits to show.
    pub(super) fn asked() -> Option<Self> {
        let (ask, answer) = ASKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        let text = ask.suggestion.chars().take(ask.longest).collect();
        Some(Self { ask, text, answer })
    }

    /// Takes `press`: a character typed goes in while there is room, Erase
    /// takes the last off, Enter answers the text and Esc none; whether the
    /// box is done.
    pub(super) fn press(&mut self, press: Press) -> bool {
        match press {
            Press::Typed(letter) | Press::Letter(letter) => {
                if !letter.is_control() && self.text.chars().count() < self.ask.longest {
                    self.text.push(letter);
                }
                false
            }
            Press::Erase => {
                self.text.pop();
                false
            }
            Press::Accept => {
                self.answer(Some(self.text.clone()));
                true
            }
            Press::Back => {
                self.answer(None);
                true
            }
            _ => false,
        }
    }

    /// Gives the waiting thread `text` and lets the input stop typing.
    pub(super) fn answer(&self, text: Option<String>) {
        TEXTING.store(false, Ordering::Release);
        let (slot, ready) = &*self.answer;
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
        ready.notify_all();
    }

    /// The letters across the box takes with all the room it wants.
    pub(super) fn columns(&self) -> usize {
        let widest = [
            self.ask.title.chars().count(),
            self.ask.description.chars().count(),
            self.text.chars().count() + 12,
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        widest.clamp(LEAST_COLUMNS, MOST_COLUMNS)
    }

    /// The text as the box shows it, its last `room` letters: a password's
    /// as stars, a letter the panels cannot draw as a question mark.
    fn shown(&self, room: usize) -> String {
        let letters: Vec<char> = self
            .text
            .chars()
            .map(|letter| {
                if self.ask.secret {
                    '*'
                } else if letter.is_ascii_graphic() || letter == ' ' {
                    letter
                } else {
                    '?'
                }
            })
            .collect();
        let skip = letters.len().saturating_sub(room);
        letters[skip..].iter().collect()
    }

    /// The box's panel, `columns` letters across.
    pub(super) fn panel(&self, columns: usize) -> Panel {
        let mut panel = Panel::new(u16::try_from(columns).unwrap_or(u16::MAX));
        let title = if self.ask.title.trim().is_empty() {
            "ENTER TEXT"
        } else {
            self.ask.title.as_str()
        };
        panel.heading(title);
        for line in wrapped(&self.ask.description, columns)
            .into_iter()
            .take(DESCRIPTION_LINES)
        {
            panel.note(&line, DIM);
        }
        let count = format!("{}/{}", self.text.chars().count(), self.ask.longest);
        let room = columns.saturating_sub(count.len() + 3);
        panel.lines.push(Line::Text {
            left: vec![typed(&self.shown(room), VALUE), span("_", GOLD)],
            right: vec![span(&count, DIM)],
        });
        panel.lines.push(Line::Text {
            left: Vec::new(),
            right: vec![
                span("ENTER", LABEL),
                span(" ACCEPTS", DIM),
                span("  ", DIM),
                span("ESC", LABEL),
                span(" CANCELS", DIM),
            ],
        });
        panel.foot();
        panel
    }
}

/// `text` in lines of at most `width` letters, broken at spaces.
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};

    use super::{Press, TextAsk, TextBox, wrapped};

    /// A box asking for a name of at most `longest` letters, starting from
    /// `suggestion`, a password when `secret`.
    fn asked(suggestion: &str, longest: usize, secret: bool) -> TextBox {
        TextBox {
            ask: TextAsk {
                title: String::from("Name"),
                description: String::from("A name for the boat"),
                suggestion: suggestion.to_owned(),
                longest,
                secret,
            },
            text: suggestion.to_owned(),
            answer: Arc::new((Mutex::new(None), Condvar::new())),
        }
    }

    /// Whether the box gave its answer, and the text it gave.
    fn answered(text_box: &TextBox) -> (bool, Option<String>) {
        let given = text_box.answer.0.lock().unwrap().clone();
        (given.is_some(), given.flatten())
    }

    /// Typed characters keep their case and stop at the longest; Erase
    /// takes the last off; Enter answers the text.
    #[test]
    fn types_erases_and_accepts() {
        let mut text_box = asked("", 4, false);
        for letter in ['A', 'b', 'C', 'd', 'E'] {
            assert!(!text_box.press(Press::Typed(letter)));
        }
        assert_eq!(text_box.text, "AbCd");
        assert!(!text_box.press(Press::Erase));
        assert!(!text_box.press(Press::Typed('\u{8}')));
        assert_eq!(text_box.text, "AbC");
        assert!(text_box.press(Press::Accept));
        assert_eq!(answered(&text_box), (true, Some(String::from("AbC"))));
    }

    /// Esc backs out with no text.
    #[test]
    fn backs_out() {
        let mut text_box = asked("Sun", 16, false);
        assert!(text_box.press(Press::Back));
        assert_eq!(answered(&text_box), (true, None));
    }

    /// A password shows as stars and a letter the panels cannot draw as a
    /// question mark; a long text shows its end.
    #[test]
    fn shows_what_can_be_drawn() {
        assert_eq!(asked("key", 16, true).shown(10), "***");
        assert_eq!(asked("été", 16, false).shown(10), "?t?");
        assert_eq!(asked("abcdef", 16, false).shown(3), "def");
    }

    /// The description breaks at spaces to fit.
    #[test]
    fn wraps_the_description() {
        assert_eq!(
            wrapped("a name for the boat", 10),
            vec![String::from("a name for"), String::from("the boat")]
        );
    }
}
