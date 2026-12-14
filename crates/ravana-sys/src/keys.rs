//! Keys pressed on this process's console, read one at a time with a
//! wait: the arrows, the keys that move by pages and to the ends, Enter,
//! Escape, Tab and the keys that type a character; and the console
//! changing size. Where the terminal is reached through pipes under the
//! compatibility layer, the same keys from the bytes it sends.

use std::collections::VecDeque;
use std::io::Read as _;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_MOUSE_INPUT, ENABLE_WINDOW_INPUT, FlushConsoleInputBuffer, GetConsoleMode,
    GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, SHIFT_PRESSED, STD_INPUT_HANDLE,
    SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows::Win32::System::Threading::WaitForSingleObject;

use crate::terminal::{Decoder, Sent};

/// A key pressed, or the console changing size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Enter.
    Enter,
    /// Escape.
    Escape,
    /// Tab.
    Tab,
    /// Shift and Tab.
    BackTab,
    /// A key that types this character.
    Char(char),
    /// The console's window or buffer changed size.
    Resized,
}

/// Virtual-key codes and the keys they are.
const NAMED: [(u16, Key); 11] = [
    (0x26, Key::Up),
    (0x28, Key::Down),
    (0x25, Key::Left),
    (0x27, Key::Right),
    (0x24, Key::Home),
    (0x23, Key::End),
    (0x21, Key::PageUp),
    (0x22, Key::PageDown),
    (0x0D, Key::Enter),
    (0x1B, Key::Escape),
    (0x09, Key::Tab),
];

/// The virtual-key code of Tab.
const TAB_CODE: u16 = 0x09;

/// This console's input, read key by key; its mode is put back when it is
/// dropped. Where the terminal is reached through pipes, the keys it sends
/// on standard input instead ([`crate::terminal`]).
#[derive(Debug)]
pub struct Keys {
    /// Where the keys come from.
    source: Source,
}

/// Where keys come from.
#[derive(Debug)]
enum Source {
    /// The console's input, and its mode before.
    Console(HANDLE, CONSOLE_MODE),
    /// The bytes the terminal sends on standard input.
    Terminal(Mutex<Stream>),
}

/// The bytes a terminal sends, as they come, decoded.
#[derive(Debug)]
struct Stream {
    /// The bytes standard input's reader hands on.
    bytes: Receiver<Vec<u8>>,
    /// Their decoder.
    decoder: Decoder,
    /// Keys decoded and not taken yet.
    waiting: VecDeque<Key>,
}

/// How long the terminal is given to send the rest of a sequence an Escape
/// began before the Escape counts as the key.
const SEQUENCE_WAIT: Duration = Duration::from_millis(30);

/// Standard input's bytes from its reader, held here while no keys are
/// open.
static READER: Mutex<Option<Receiver<Vec<u8>>>> = Mutex::new(None);

impl Keys {
    /// The console's input, with keys pressed before discarded and size
    /// changes reported; where the terminal is reached through pipes, the
    /// keys it sends on standard input; `None` when standard input is
    /// neither.
    pub fn open() -> Option<Self> {
        if crate::terminal::passed_through() {
            let stream = Stream {
                bytes: standard_input()?,
                decoder: Decoder::default(),
                waiting: VecDeque::new(),
            };
            return Some(Self {
                source: Source::Terminal(Mutex::new(stream)),
            });
        }
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok()?;
        let mut mode = CONSOLE_MODE(0);
        unsafe { GetConsoleMode(input, &raw mut mode) }.ok()?;
        let wanted = (mode | ENABLE_WINDOW_INPUT) & !ENABLE_MOUSE_INPUT;
        let _ = unsafe { SetConsoleMode(input, wanted) };
        let _ = unsafe { FlushConsoleInputBuffer(input) };
        Some(Self {
            source: Source::Console(input, mode),
        })
    }

    /// The next key pressed within `wait`; `None` when none was, or the
    /// console could not be read.
    pub fn next(&self, wait: Duration) -> Option<Key> {
        match &self.source {
            Source::Console(input, _) => console_key(*input, wait),
            Source::Terminal(stream) => terminal_key(
                &mut stream.lock().unwrap_or_else(PoisonError::into_inner),
                wait,
            ),
        }
    }
}

impl Drop for Keys {
    /// Puts the console's input mode back as it was; hands standard input's
    /// bytes back for the next keys opened.
    fn drop(&mut self) {
        match &mut self.source {
            Source::Console(input, mode) => {
                let _ = unsafe { SetConsoleMode(*input, *mode) };
            }
            Source::Terminal(stream) => {
                let stream = stream.get_mut().unwrap_or_else(PoisonError::into_inner);
                let (_, none) = std::sync::mpsc::channel();
                let bytes = std::mem::replace(&mut stream.bytes, none);
                *READER.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes);
            }
        }
    }
}

/// The next key pressed on the console `input` within `wait`; `None` when
/// none was, or the console could not be read.
fn console_key(input: HANDLE, wait: Duration) -> Option<Key> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let milliseconds = u32::try_from(left.as_millis()).unwrap_or(u32::MAX);
        if unsafe { WaitForSingleObject(input, milliseconds) } != WAIT_OBJECT_0 {
            return None;
        }
        let mut events = [INPUT_RECORD::default(); 1];
        let mut read = 0_u32;
        if unsafe { ReadConsoleInputW(input, &mut events, &raw mut read) }.is_err() || read == 0 {
            return None;
        }
        if let Some(key) = events.first().and_then(key_of) {
            return Some(key);
        }
    }
}

/// Standard input's bytes as they come, from a reader thread started at
/// the first ask; none while other keys hold them, or where no reader
/// could be started.
fn standard_input() -> Option<Receiver<Vec<u8>>> {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(String::from("ravana-terminal-keys"))
            .spawn(move || read_input(&sender));
        if spawned.is_ok() {
            *READER.lock().unwrap_or_else(PoisonError::into_inner) = Some(receiver);
        }
    });
    READER.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// Hands each read of standard input's bytes to `sender` until standard
/// input ends or nothing takes them.
fn read_input(sender: &Sender<Vec<u8>>) {
    let mut input = std::io::stdin().lock();
    let mut buffer = [0_u8; 256];
    while let Ok(read) = input.read(&mut buffer) {
        if read == 0 || sender.send(buffer[..read].to_vec()).is_err() {
            return;
        }
    }
}

/// The next key the terminal sent within `wait`, its size reports taken as
/// they come; `None` when none was, or standard input ended.
fn terminal_key(stream: &mut Stream, wait: Duration) -> Option<Key> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(key) = stream.waiting.pop_front() {
            return Some(key);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let holding = stream.decoder.holding();
        let pause = if holding { SEQUENCE_WAIT } else { left };
        let sent = match stream.bytes.recv_timeout(pause) {
            Ok(bytes) => stream.decoder.feed(&bytes),
            Err(RecvTimeoutError::Timeout) if holding => stream.decoder.idle(),
            Err(_) => return None,
        };
        for one in sent {
            match one {
                Sent::Key(key) => stream.waiting.push_back(key),
                Sent::Size(columns, rows) => {
                    crate::terminal::note_size(columns, rows);
                    stream.waiting.push_back(Key::Resized);
                }
            }
        }
        if stream.waiting.is_empty() && !stream.decoder.holding() && Instant::now() >= deadline {
            return None;
        }
    }
}

/// The key `event` is when it is a key going down, or a size change.
fn key_of(event: &INPUT_RECORD) -> Option<Key> {
    let kind = u32::from(event.EventType);
    if kind == WINDOW_BUFFER_SIZE_EVENT {
        return Some(Key::Resized);
    }
    if kind != KEY_EVENT {
        return None;
    }
    let key = unsafe { event.Event.KeyEvent };
    if !key.bKeyDown.as_bool() {
        return None;
    }
    let code = key.wVirtualKeyCode;
    if code == TAB_CODE && key.dwControlKeyState & SHIFT_PRESSED != 0 {
        return Some(Key::BackTab);
    }
    if let Some(&(_, named)) = NAMED.iter().find(|&&(at, _)| at == code) {
        return Some(named);
    }
    let unit = unsafe { key.uChar.UnicodeChar };
    char::from_u32(u32::from(unit))
        .filter(|typed| !typed.is_control())
        .map(Key::Char)
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::{
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, SHIFT_PRESSED,
    };
    use windows::core::BOOL;

    use super::{Key, key_of};

    /// A key event for the virtual key `code` typing `typed`, going down
    /// when `down`, with the control keys `state`.
    fn key(code: u16, typed: u16, down: bool, state: u32) -> INPUT_RECORD {
        INPUT_RECORD {
            EventType: 1,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: BOOL::from(down),
                    wVirtualKeyCode: code,
                    uChar: KEY_EVENT_RECORD_0 { UnicodeChar: typed },
                    dwControlKeyState: state,
                    ..KEY_EVENT_RECORD::default()
                },
            },
        }
    }

    /// Arrows, Enter, Escape and Tab are named, Shift and Tab goes back,
    /// letters type themselves, and keys going up, modifiers alone and
    /// mouse events are no key; a size change is reported.
    #[test]
    fn reads_keys() {
        assert_eq!(key_of(&key(0x26, 0, true, 0)), Some(Key::Up));
        assert_eq!(key_of(&key(0x27, 0, true, 0)), Some(Key::Right));
        assert_eq!(key_of(&key(0x0D, 13, true, 0)), Some(Key::Enter));
        assert_eq!(key_of(&key(0x1B, 27, true, 0)), Some(Key::Escape));
        assert_eq!(key_of(&key(0x09, 9, true, 0)), Some(Key::Tab));
        assert_eq!(
            key_of(&key(0x09, 9, true, SHIFT_PRESSED)),
            Some(Key::BackTab)
        );
        assert_eq!(
            key_of(&key(0x53, u16::from(b's'), true, 0)),
            Some(Key::Char('s'))
        );
        assert_eq!(key_of(&key(0x26, 0, false, 0)), None);
        assert_eq!(key_of(&key(0x10, 0, true, 0)), None);
        let mouse = INPUT_RECORD {
            EventType: 2,
            ..INPUT_RECORD::default()
        };
        assert_eq!(key_of(&mouse), None);
        let resized = INPUT_RECORD {
            EventType: 4,
            ..INPUT_RECORD::default()
        };
        assert_eq!(key_of(&resized), Some(Key::Resized));
    }
}
