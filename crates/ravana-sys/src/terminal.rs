//! The terminal of the shell that started Ravana under the compatibility
//! layer that runs Windows programs on Linux, reached through pipes:
//! Ravana's Linux script hands the layer pipes in place of the terminal,
//! whose console would print colour codes and box lines as text, and says
//! so with `RAVANA_TERMINAL=vt` and the terminal's size in
//! `RAVANA_TERMINAL_SIZE`. Ravana writes colour codes and box lines
//! straight through for the terminal to draw, and reads the keys the
//! terminal sends as bytes: the arrows, the keys that move by pages and to
//! the ends, Enter, Escape, Tab, Shift+Tab and typed characters, and the
//! size reports the script sends as the terminal changes size.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::keys::Key;

/// `RAVANA_LAYER_TERMINAL`: `0` takes no terminal through pipes under the
/// compatibility layer, where views are then lines.
const SWITCH: &str = "RAVANA_LAYER_TERMINAL";

/// What the Linux script sets where it hands the layer pipes in place of
/// the terminal: `vt`.
const TERMINAL: &str = "RAVANA_TERMINAL";

/// The terminal's rows and columns as the script found them, as `stty
/// size` prints them.
const SIZE: &str = "RAVANA_TERMINAL_SIZE";

/// The terminal's columns and rows it reported last, the columns in the
/// high half; 0 before any report.
static REPORTED: AtomicU32 = AtomicU32::new(0);

/// The byte that starts a sequence: Escape.
const ESCAPE: u8 = 0x1b;

/// Whether Ravana's terminal is reached through pipes: under the
/// compatibility layer, where the script says so, unless
/// `RAVANA_LAYER_TERMINAL` is `0`.
pub fn passed_through() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::layer::layered()
        && *ON.get_or_init(|| {
            through(
                std::env::var(TERMINAL).ok().as_deref(),
                std::env::var(SWITCH).ok().as_deref(),
            )
        })
}

/// Whether the script's word `terminal`, with the switch's text `switch`
/// (each none when unset), takes the terminal through pipes.
fn through(terminal: Option<&str>, switch: Option<&str>) -> bool {
    terminal == Some("vt") && switch != Some("0")
}

/// The terminal's columns and rows: those it reported last, else those
/// the script found as it started; none where neither is known.
pub fn size() -> Option<(u16, u16)> {
    let reported = REPORTED.load(Ordering::Relaxed);
    if reported != 0 {
        let columns = u16::try_from(reported >> 16).ok()?;
        let rows = u16::try_from(reported & 0xffff).ok()?;
        return Some((columns, rows));
    }
    stty_size(&std::env::var(SIZE).ok()?)
}

/// The columns and rows `text` names as `stty size` prints them, rows
/// first; none for anything else or a side of 0.
fn stty_size(text: &str) -> Option<(u16, u16)> {
    let mut words = text.split_whitespace();
    let rows: u16 = words.next()?.parse().ok()?;
    let columns: u16 = words.next()?.parse().ok()?;
    (rows > 0 && columns > 0 && words.next().is_none()).then_some((columns, rows))
}

/// Notes the size the terminal reported, `columns` by `rows`.
pub(crate) fn note_size(columns: u16, rows: u16) {
    REPORTED.store(
        u32::from(columns) << 16 | u32::from(rows),
        Ordering::Relaxed,
    );
}

/// What bytes the terminal sent stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sent {
    /// A key.
    Key(Key),
    /// The terminal's size, columns and rows.
    Size(u16, u16),
}

/// Reads keys and size reports from the bytes the terminal sends, a
/// sequence or character cut between two reads held for the next.
#[derive(Debug, Default)]
pub(crate) struct Decoder {
    /// Bytes of a sequence or character not whole yet.
    held: Vec<u8>,
}

/// What a sequence at the start of some bytes is: what it stands for, if
/// anything, and its length; or that it is not whole yet.
enum Read {
    /// A whole sequence of this many bytes, standing for this or nothing.
    Whole(Option<Sent>, usize),
    /// Not whole yet.
    Cut,
}

impl Decoder {
    /// What `bytes`, after the bytes held, stand for, in order; a sequence
    /// or character not whole yet is held for the next bytes.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Sent> {
        self.held.extend_from_slice(bytes);
        let mut sent = Vec::new();
        let mut at = 0;
        while at < self.held.len() {
            match read(&self.held[at..]) {
                Read::Whole(found, length) => {
                    sent.extend(found);
                    at += length;
                }
                Read::Cut => break,
            }
        }
        self.held.drain(..at);
        sent
    }

    /// Whether bytes are held for a sequence not whole yet.
    pub(crate) fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// What the bytes held stand for once no more came for a while: a lone
    /// Escape is the key itself, and the rest is read again after it.
    pub(crate) fn idle(&mut self) -> Vec<Sent> {
        if self.held.first() != Some(&ESCAPE) {
            self.held.clear();
            return Vec::new();
        }
        let rest: Vec<u8> = self.held.drain(..).skip(1).collect();
        let mut sent = vec![Sent::Key(Key::Escape)];
        sent.extend(self.feed(&rest));
        sent
    }
}

/// What the sequence or character at the start of `bytes` is.
fn read(bytes: &[u8]) -> Read {
    match bytes {
        [] | [ESCAPE] | [ESCAPE, b'[' | b'O'] => Read::Cut,
        [ESCAPE, b'[', rest @ ..] => control(rest),
        [ESCAPE, b'O', last, ..] => Read::Whole(shifted(*last), 3),
        [ESCAPE, ..] => Read::Whole(Some(Sent::Key(Key::Escape)), 1),
        [b'\r' | b'\n', ..] => Read::Whole(Some(Sent::Key(Key::Enter)), 1),
        [b'\t', ..] => Read::Whole(Some(Sent::Key(Key::Tab)), 1),
        [first, ..] if *first < 0x20 || *first == 0x7f => Read::Whole(None, 1),
        [first, ..] if first.is_ascii() => {
            Read::Whole(Some(Sent::Key(Key::Char(char::from(*first)))), 1)
        }
        _ => character(bytes),
    }
}

/// The key a sequence of Escape, `O` and `last` stands for: an arrow or
/// an end, as a terminal in its application mode sends them.
fn shifted(last: u8) -> Option<Sent> {
    let key = match last {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        _ => return None,
    };
    Some(Sent::Key(key))
}

/// What a control sequence is whose bytes after Escape and `[` are
/// `rest`: its numbers, then its last byte.
fn control(rest: &[u8]) -> Read {
    let Some(end) = rest.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
        return if rest.len() > 32 {
            Read::Whole(None, 2 + rest.len())
        } else {
            Read::Cut
        };
    };
    let numbers: Vec<u16> = std::str::from_utf8(&rest[..end])
        .unwrap_or_default()
        .split(';')
        .map(|number| number.parse().unwrap_or(0))
        .collect();
    let first = numbers.first().copied().unwrap_or(0);
    let found = match rest[end] {
        b'A' => Some(Sent::Key(Key::Up)),
        b'B' => Some(Sent::Key(Key::Down)),
        b'C' => Some(Sent::Key(Key::Right)),
        b'D' => Some(Sent::Key(Key::Left)),
        b'H' => Some(Sent::Key(Key::Home)),
        b'F' => Some(Sent::Key(Key::End)),
        b'Z' => Some(Sent::Key(Key::BackTab)),
        b'~' => match first {
            1 | 7 => Some(Sent::Key(Key::Home)),
            4 | 8 => Some(Sent::Key(Key::End)),
            5 => Some(Sent::Key(Key::PageUp)),
            6 => Some(Sent::Key(Key::PageDown)),
            _ => None,
        },
        b't' => match numbers.as_slice() {
            [8, rows, columns] if *rows > 0 && *columns > 0 => Some(Sent::Size(*columns, *rows)),
            _ => None,
        },
        _ => None,
    };
    Read::Whole(found, 2 + end + 1)
}

/// The character a UTF-8 sequence at the start of `bytes` encodes, as a
/// key unless it is a control; cut while it is not whole; a byte that
/// starts none is passed over.
fn character(bytes: &[u8]) -> Read {
    let length = match bytes[0] {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => return Read::Whole(None, 1),
    };
    if bytes.len() < length {
        return Read::Cut;
    }
    let found = std::str::from_utf8(&bytes[..length])
        .ok()
        .and_then(|text| text.chars().next())
        .filter(|typed| !typed.is_control())
        .map(|typed| Sent::Key(Key::Char(typed)));
    Read::Whole(found, length)
}

#[cfg(test)]
mod tests {
    use super::{Decoder, Sent, stty_size, through};
    use crate::keys::Key;

    /// The keys a whole run of bytes stands for, decoded at once.
    fn keys(bytes: &[u8]) -> Vec<Sent> {
        let mut decoder = Decoder::default();
        let mut sent = decoder.feed(bytes);
        sent.extend(decoder.idle());
        sent
    }

    /// The arrows, ends and page keys in every form terminals send them,
    /// Shift+Tab, Enter as a carriage return or a line feed, Tab, typed
    /// characters in UTF-8, and controls and unknown sequences passed
    /// over.
    #[test]
    fn reads_keys() {
        let key = Sent::Key;
        assert_eq!(
            keys(b"\x1b[A\x1b[B\x1b[C\x1b[D\x1bOA\x1bOD\x1b[1;5C"),
            [
                key(Key::Up),
                key(Key::Down),
                key(Key::Right),
                key(Key::Left),
                key(Key::Up),
                key(Key::Left),
                key(Key::Right)
            ]
        );
        assert_eq!(
            keys(b"\x1b[H\x1b[F\x1bOH\x1bOF\x1b[1~\x1b[4~\x1b[7~\x1b[8~"),
            [
                key(Key::Home),
                key(Key::End),
                key(Key::Home),
                key(Key::End),
                key(Key::Home),
                key(Key::End),
                key(Key::Home),
                key(Key::End)
            ]
        );
        assert_eq!(
            keys(b"\x1b[5~\x1b[6~\x1b[Z\r\n\tq"),
            [
                key(Key::PageUp),
                key(Key::PageDown),
                key(Key::BackTab),
                key(Key::Enter),
                key(Key::Enter),
                key(Key::Tab),
                key(Key::Char('q'))
            ]
        );
        assert_eq!(
            keys("é→\u{1}\x7f\x1b[3~\x1b[99x".as_bytes()),
            [key(Key::Char('é')), key(Key::Char('→'))]
        );
    }

    /// A lone Escape is the key once no more bytes come, and an Escape
    /// before a plain byte is the key and then that byte's; sequences and
    /// characters cut between reads are read whole from the next.
    #[test]
    fn reads_cut_sequences_and_lone_escapes() {
        let mut decoder = Decoder::default();
        assert_eq!(decoder.feed(b"\x1b"), []);
        assert!(decoder.holding());
        assert_eq!(decoder.idle(), [Sent::Key(Key::Escape)]);
        assert!(!decoder.holding());
        assert_eq!(
            decoder.feed(b"\x1bq"),
            [Sent::Key(Key::Escape), Sent::Key(Key::Char('q'))]
        );
        assert_eq!(decoder.feed(b"\x1b["), []);
        assert_eq!(decoder.feed(b"5"), []);
        assert_eq!(decoder.feed(b"~"), [Sent::Key(Key::PageUp)]);
        let arrow = "→".as_bytes();
        assert_eq!(decoder.feed(&arrow[..1]), []);
        assert_eq!(decoder.feed(&arrow[1..]), [Sent::Key(Key::Char('→'))]);
        assert!(!decoder.holding());
    }

    /// A size report gives columns and rows; one with a side of 0 or the
    /// wrong numbers is passed over; `stty size` prints rows first.
    #[test]
    fn reads_sizes() {
        assert_eq!(keys(b"\x1b[8;50;160t"), [Sent::Size(160, 50)]);
        assert_eq!(keys(b"\x1b[8;0;160t\x1b[8;50t"), []);
        assert_eq!(stty_size("50 160\n"), Some((160, 50)));
        assert_eq!(stty_size("50"), None);
        assert_eq!(stty_size("0 160"), None);
        assert_eq!(stty_size("50 160 2"), None);
    }

    /// The terminal is taken through pipes only where the script says
    /// `vt`, unless the switch is exactly `0`.
    #[test]
    fn passes_through_only_where_told() {
        assert!(through(Some("vt"), None));
        assert!(through(Some("vt"), Some("1")));
        assert!(!through(Some("vt"), Some("0")));
        assert!(!through(None, None));
        assert!(!through(Some("console"), None));
    }
}
