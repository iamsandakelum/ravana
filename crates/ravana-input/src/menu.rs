//! Ravana's settings menu as the input sees it. While the menu is open the
//! keys, the mouse and the pads go to it and the game gets none of them:
//! the arrows, Page Up and Down, Home and End, Enter, Esc, Tab and
//! Backspace move through it, a held key repeating as Windows repeats it;
//! the slash opens its search, read through the keyboard layout of the
//! game's window as letters and figures are, and the numpad's divide too;
//! the pointer, the primary button and the wheel point, click and scroll.
//! On a pad the D-pad and the left stick move, repeating while held, A
//! takes a row, B and Menu go back, Y opens the search and the shoulders
//! turn the pages. View and Menu pressed together open and close it, as
//! F4 does; both sticks pressed go to the game. Buttons and triggers held as it closes stay from the
//! game until let go. What the menu is told goes to the listener the
//! runtime sets; with none the menu is never open. All of it runs on the
//! input's own thread.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, HKL, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, ToUnicodeEx,
    VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, GetWindowThreadProcessId,
};

use crate::context::Micros;
use crate::key::{self, Key, Stroke};
use crate::pad::{self, Pad};

/// How long a pad's direction is held before it repeats, in
/// microseconds.
const FIRST_REPEAT: Micros = 350_000;

/// How often it repeats after that, in microseconds.
const REPEAT: Micros = 90_000;

/// How far a stick is pushed to count as a direction, of 1.
const PUSHED: f32 = 0.5;

/// How far a trigger is pulled to count as held, of 1.
const PULLED: f32 = 0.1;

/// What the menu is told.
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

/// The keys that move through the menu and what each tells it.
const MOVES: [(Key, Press); 12] = [
    (key::ESC, Press::Back),
    (key::ENTER, Press::Accept),
    (Key::scan(0x1C, true), Press::Accept),
    (Key::scan(0x0E, false), Press::Erase),
    (Key::scan(0x48, true), Press::Up),
    (Key::scan(0x50, true), Press::Down),
    (Key::scan(0x4B, true), Press::Left),
    (Key::scan(0x4D, true), Press::Right),
    (Key::scan(0x49, true), Press::PageUp),
    (Key::scan(0x51, true), Press::PageDown),
    (Key::scan(0x47, true), Press::Home),
    (Key::scan(0x4F, true), Press::End),
];

/// The keys held while a letter is not typed: Ctrl and Alt.
const NOT_TYPING: [Key; 4] = [key::LCTRL, Key::scan(0x1D, true), key::LALT, key::RALT];

/// The numpad's divide, which types a slash whatever the layout.
const DIVIDE: Key = Key::scan(0x35, true);

/// The pad's buttons that tell the menu something, and what.
const BUTTONS: [(u32, Press); 6] = [
    (pad::A, Press::Accept),
    (pad::B, Press::Back),
    (pad::MENU, Press::Back),
    (pad::Y, Press::Search),
    (pad::LEFT_SHOULDER, Press::PreviousPage),
    (pad::RIGHT_SHOULDER, Press::NextPage),
];

/// The D-pad's directions and what each tells the menu.
const DIRECTIONS: [(u32, Press); 4] = [
    (pad::UP, Press::Up),
    (pad::DOWN, Press::Down),
    (pad::LEFT, Press::Left),
    (pad::RIGHT, Press::Right),
];

/// View and Menu pressed together, which open and close the menu; both
/// sticks pressed go to the game, whose special ability they are.
const CHORD: u32 = pad::VIEW | pad::MENU;

/// How far apart View's and Menu's presses may come and still count as
/// pressed together.
const CHORD_WINDOW: Micros = 250_000;

/// The menu: whether it is open, and where its presses go, each with
/// whether a pad made it.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// Whether the menu is open.
    pub open: fn() -> bool,
    /// Takes a press, and whether a pad made it.
    pub press: fn(Press, bool),
    /// Whether the menu shows a box the game asks for text in, so keys
    /// type the characters of the player's keyboard layout.
    pub texting: fn() -> bool,
}

/// The menu, once set.
static LISTENER: OnceLock<Listener> = OnceLock::new();

/// Sends the menu's presses to `listener`, which says whether it is open;
/// only the first listener counts.
pub fn on_menu(listener: Listener) {
    let _ = LISTENER.set(listener);
}

/// Whether the menu is open; never without a listener.
pub(crate) fn open() -> bool {
    LISTENER.get().is_some_and(|listener| (listener.open)())
}

/// Whether the menu shows a box of text; never without a listener.
fn texting() -> bool {
    LISTENER.get().is_some_and(|listener| (listener.texting)())
}

/// What `key` going down tells a box of text: Enter, Esc and Backspace
/// their moves, any other key the character it types, `typed`.
fn text_press(key: Key, typed: Option<char>) -> Option<Press> {
    MOVES
        .iter()
        .find(|(moving, _)| *moving == key)
        .map(|&(_, press)| press)
        .filter(|press| matches!(press, Press::Accept | Press::Back | Press::Erase))
        .or_else(|| typed.map(Press::Typed))
}

/// Tells the menu `press`, made by a pad when `by_pad`.
fn send(press: Press, by_pad: bool) {
    if let Some(listener) = LISTENER.get() {
        (listener.press)(press, by_pad);
    }
}

/// What `key` going down tells the menu, Shift held or not, `letter` the
/// letter, figure or space it types; none for a key the menu does not
/// take.
#[must_use]
pub(crate) fn key_press(key: Key, shifted: bool, letter: Option<char>) -> Option<Press> {
    if key == key::TAB {
        return Some(if shifted {
            Press::PreviousPage
        } else {
            Press::NextPage
        });
    }
    MOVES
        .iter()
        .find(|(moving, _)| *moving == key)
        .map(|&(_, press)| press)
        .or_else(|| letter.map(Press::Letter))
}

/// Whether the key of virtual key `code`, Shift as `shifted`, types the
/// slash, `slash` the virtual key and Shift that do in the layout.
fn types_slash(code: u32, shifted: bool, slash: Option<(u32, bool)>) -> bool {
    slash.is_some_and(|(wanted, shift)| wanted == code && shift == shifted)
}

/// The virtual key and Shift that type the slash in `layout`; none where
/// no key does, or one does only with Ctrl or Alt too.
fn slash_in(layout: HKL) -> Option<(u32, bool)> {
    let scanned = unsafe { VkKeyScanExW(u16::from(b'/'), layout) };
    let [code, state] = scanned.to_le_bytes();
    (scanned != -1 && state & !1 == 0).then_some((u32::from(code), state & 1 != 0))
}

/// The letter or figure virtual key `code` stands for, small; none for
/// another.
fn letter_of(code: u32) -> Option<char> {
    let c = char::from_u32(code)?;
    (c.is_ascii_uppercase() || c.is_ascii_digit()).then(|| c.to_ascii_lowercase())
}

/// The direction `pad` holds: the D-pad's, else the left stick's further
/// axis pushed past [`PUSHED`].
fn direction(pad: &Pad) -> Option<Press> {
    if let Some(&(_, press)) = DIRECTIONS.iter().find(|(bit, _)| pad.buttons & bit != 0) {
        return Some(press);
    }
    let (x, y) = (pad.left_x, pad.left_y);
    if x.abs().max(y.abs()) < PUSHED {
        None
    } else if y.abs() >= x.abs() {
        Some(if y > 0.0 { Press::Up } else { Press::Down })
    } else {
        Some(if x > 0.0 { Press::Right } else { Press::Left })
    }
}

/// `at` of `of` pixels in 65,536ths; none off the range.
fn fraction(at: i32, of: i32) -> Option<u16> {
    (of > 0 && (0..of).contains(&at))
        .then(|| u16::try_from(i64::from(at) * 65_536 / i64::from(of)).unwrap_or(u16::MAX))
}

/// `window`, an address, as a handle.
fn handle(window: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(window))
}

/// Where the pointer is over the client area of `window`, an address, in
/// 65,536ths of its width and height; none off it or when Windows does
/// not say.
fn pointer(window: usize) -> Option<(u16, u16)> {
    let hwnd = handle(window);
    let mut point = POINT::default();
    let mut area = RECT::default();
    unsafe { GetCursorPos(&raw mut point) }.ok()?;
    if !unsafe { ScreenToClient(hwnd, &raw mut point) }.as_bool() {
        return None;
    }
    unsafe { GetClientRect(hwnd, &raw mut area) }.ok()?;
    Some((
        fraction(point.x, area.right)?,
        fraction(point.y, area.bottom)?,
    ))
}

/// The keyboard layout of the thread of `window`, an address.
fn layout_of(window: usize) -> HKL {
    let thread = unsafe { GetWindowThreadProcessId(handle(window), None) };
    unsafe { GetKeyboardLayout(thread) }
}

/// A keyboard layout as the menu reads it.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// The layout.
    handle: HKL,
    /// The virtual key and Shift that type the slash in it.
    slash: Option<(u32, bool)>,
}

/// What the input's thread keeps for the menu from one read to the next.
#[derive(Debug, Default)]
pub(crate) struct Feed {
    /// The pads' buttons at the last read.
    buttons: u32,
    /// When View and Menu were last pressed, for their chord.
    chord_at: [Option<Micros>; 2],
    /// The direction the pads hold, and when it repeats next.
    held: Option<(Press, Micros)>,
    /// Whether the menu was open at the last read.
    was_open: bool,
    /// The pointer's place as last told.
    pointer: Option<(u16, u16)>,
    /// The buttons held as the menu closed, kept from the game until let
    /// go, and whether each trigger was.
    kept: (u32, bool, bool),
    /// The keyboard layout letters and the slash are read through, read
    /// as the menu opens.
    layout: Option<Layout>,
}

impl Feed {
    /// Whether the pads' `pad` at `now` holds View and Menu together where
    /// the last read did not, their presses no more than [`CHORD_WINDOW`]
    /// apart: the menu opens or closes.
    pub(crate) fn toggles(&self, pad: &Pad, now: Micros) -> bool {
        if pad.buttons & CHORD != CHORD || self.buttons & CHORD == CHORD {
            return false;
        }
        let pressed_at = |bit: u32, at: Option<Micros>| {
            if self.buttons & bit == 0 {
                Some(now)
            } else {
                at
            }
        };
        let view = pressed_at(pad::VIEW, self.chord_at[0]);
        let menu = pressed_at(pad::MENU, self.chord_at[1]);
        view.zip(menu)
            .is_some_and(|(view, menu)| view.abs_diff(menu) <= CHORD_WINDOW)
    }

    /// Takes the pads' `pad` at `now`: while the menu is `open`, the
    /// buttons pressed since the last read and the direction held,
    /// repeating, go to the menu.
    pub(crate) fn pad(&mut self, pad: &Pad, open: bool, now: Micros) {
        let pressed = pad.buttons & !self.buttons;
        self.buttons = pad.buttons;
        for (place, bit) in [pad::VIEW, pad::MENU].into_iter().enumerate() {
            if pressed & bit != 0 {
                self.chord_at[place] = Some(now);
            }
        }
        if !open || pad.buttons & CHORD == CHORD {
            self.held = None;
            return;
        }
        for &(bit, press) in &BUTTONS {
            if pressed & bit != 0 {
                send(press, true);
            }
        }
        match (direction(pad), self.held) {
            (None, _) => self.held = None,
            (Some(press), Some((held, next))) if press == held => {
                if now >= next {
                    send(press, true);
                    self.held = Some((press, now + REPEAT));
                }
            }
            (Some(press), _) => {
                send(press, true);
                self.held = Some((press, now + FIRST_REPEAT));
            }
        }
    }

    /// The pads' `pad` as the game gets it: nothing while the menu is
    /// `open`, and after it closes the buttons and triggers held as it
    /// closed kept back until let go.
    pub(crate) fn pass(&mut self, pad: Pad, open: bool) -> Pad {
        if open {
            self.was_open = true;
            return Pad::default();
        }
        if std::mem::take(&mut self.was_open) {
            self.kept = (
                pad.buttons,
                pad.left_trigger > PULLED,
                pad.right_trigger > PULLED,
            );
            self.layout = None;
            self.pointer = None;
        }
        self.kept.0 &= pad.buttons;
        self.kept.1 &= pad.left_trigger > PULLED;
        self.kept.2 &= pad.right_trigger > PULLED;
        Pad {
            buttons: pad.buttons & !self.kept.0,
            left_trigger: if self.kept.1 { 0.0 } else { pad.left_trigger },
            right_trigger: if self.kept.2 { 0.0 } else { pad.right_trigger },
            ..pad
        }
    }

    /// Tells the menu what the keys of `strokes` did, a held key's repeats
    /// counted, with Shift, Ctrl and Alt as `held` has them, the letters
    /// read through the keyboard layout of `window`, an address.
    pub(crate) fn keys(&mut self, strokes: &[Stroke], held: &[bool], window: usize) {
        let down = |key: Key| held.get(key.index()).copied().unwrap_or(false);
        let shifted = down(key::LSHIFT) || down(key::RSHIFT);
        let typing = !NOT_TYPING.iter().any(|&key| down(key));
        let texting = texting();
        for stroke in strokes {
            let Stroke::Down(key) = *stroke else {
                continue;
            };
            if texting {
                if let Some(press) = text_press(key, self.typed(key, held, window)) {
                    send(press, false);
                }
                continue;
            }
            let press = if typing && self.slash(key, shifted, window) {
                Some(Press::Search)
            } else {
                let letter = if typing {
                    self.letter(key, window)
                } else {
                    None
                };
                key_press(key, shifted, letter)
            };
            if let Some(press) = press {
                send(press, false);
            }
        }
    }

    /// Whether `key` going down, Shift as `shifted`, types the slash in the
    /// keyboard layout of `window`, an address, or is the numpad's divide.
    fn slash(&mut self, key: Key, shifted: bool, window: usize) -> bool {
        if key == DIVIDE {
            return true;
        }
        let Some((code, false)) = key.scan_code() else {
            return false;
        };
        let layout = self.layout(window);
        let typed =
            unsafe { MapVirtualKeyExW(u32::from(code), MAPVK_VSC_TO_VK_EX, Some(layout.handle)) };
        types_slash(typed, shifted, layout.slash)
    }

    /// The keyboard layout of `window`, an address, read the first time.
    fn layout(&mut self, window: usize) -> Layout {
        *self.layout.get_or_insert_with(|| {
            let handle = layout_of(window);
            Layout {
                handle,
                slash: slash_in(handle),
            }
        })
    }

    /// The character the keyboard layout of `window`, an address, types
    /// with `key`, Shift, Alt Gr and Caps Lock as `held` and the keyboard
    /// have them; none for a key that types none, a dead key, or one that
    /// types more than one character.
    fn typed(&mut self, key: Key, held: &[bool], window: usize) -> Option<char> {
        let (code, extended) = key.scan_code()?;
        let scan = u32::from(code) | if extended { 0xE000 } else { 0 };
        let layout = self.layout(window).handle;
        let virtual_key = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, Some(layout)) };
        if virtual_key == 0 {
            return None;
        }
        let down = |key: Key| held.get(key.index()).copied().unwrap_or(false);
        let mut state = [0_u8; 256];
        let mut press = |codes: &[usize]| {
            for &at in codes {
                state[at] = 0x80;
            }
        };
        if down(key::LSHIFT) || down(key::RSHIFT) {
            press(&[0x10, 0xA0]);
        }
        if down(key::LCTRL) || down(Key::scan(0x1D, true)) {
            press(&[0x11, 0xA2]);
        }
        if down(key::LALT) {
            press(&[0x12, 0xA4]);
        }
        if down(key::RALT) {
            press(&[0x11, 0x12, 0xA2, 0xA5]);
        }
        if unsafe { GetKeyState(0x14) } & 1 != 0 {
            state[0x14] = 1;
        }
        let mut buffer = [0_u16; 8];
        let written =
            unsafe { ToUnicodeEx(virtual_key, scan, &state, &mut buffer, 0x4, Some(layout)) };
        (written == 1)
            .then(|| char::from_u32(u32::from(buffer[0])))
            .flatten()
            .filter(|typed| !typed.is_control())
    }

    /// The letter or figure the keyboard layout of `window`, an address,
    /// types with `key`, small, or the space bar's space; none for another
    /// key.
    fn letter(&mut self, key: Key, window: usize) -> Option<char> {
        if key == key::SPACE {
            return Some(' ');
        }
        let (code, extended) = key.scan_code()?;
        if extended {
            return None;
        }
        let layout = self.layout(window).handle;
        letter_of(unsafe { MapVirtualKeyExW(u32::from(code), MAPVK_VSC_TO_VK_EX, Some(layout)) })
    }

    /// Tells the menu where the pointer is over `window`, an address, when
    /// it moved, and while it is `over` the window each press of the
    /// primary button among `strokes` and each notch among `notches`.
    pub(crate) fn mouse(&mut self, strokes: &[Stroke], notches: &[Key], window: usize, over: bool) {
        let place = pointer(window);
        if let Some((x, y)) = place
            && self.pointer != place
        {
            self.pointer = place;
            send(Press::Point(x, y), false);
        }
        if !over {
            return;
        }
        if let Some((x, y)) = place {
            for stroke in strokes {
                if *stroke == Stroke::Down(Key::mouse(1)) {
                    send(Press::Click(x, y), false);
                }
            }
        }
        for notch in notches {
            let turn = match *notch {
                Key::WHEEL_UP => 1,
                Key::WHEEL_DOWN => -1,
                _ => continue,
            };
            send(Press::Wheel(turn), false);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{
        CHORD_WINDOW, DIVIDE, Feed, Listener, Press, direction, fraction, key_press, letter_of,
        on_menu, open, text_press, types_slash,
    };
    use crate::key::{self, Key, Stroke};
    use crate::pad::{self, Pad};

    /// What the test's menu was told.
    static TOLD: Mutex<Vec<(Press, bool)>> = Mutex::new(Vec::new());

    /// The test's menu, always open.
    const fn always_open() -> bool {
        true
    }

    /// A menu that never shows a box of text.
    const fn never() -> bool {
        false
    }

    /// In a box of text Enter takes it, Esc backs out and Backspace erases,
    /// any other key types the character its layout gives, case and all,
    /// and a key typing none, such as an arrow or Tab, does nothing.
    #[test]
    fn a_text_box_takes_typed_characters() {
        assert_eq!(text_press(key::ENTER, None), Some(Press::Accept));
        assert_eq!(text_press(key::ESC, None), Some(Press::Back));
        assert_eq!(text_press(Key::scan(0x0E, false), None), Some(Press::Erase));
        assert_eq!(
            text_press(Key::scan(0x12, false), Some('É')),
            Some(Press::Typed('É'))
        );
        assert_eq!(text_press(Key::scan(0x48, true), None), None);
        assert_eq!(text_press(key::TAB, None), None);
    }

    /// Notes what the test's menu is told.
    fn note(press: Press, by_pad: bool) {
        TOLD.lock().unwrap().push((press, by_pad));
    }

    /// What the test's menu was told since the last look.
    fn told() -> Vec<(Press, bool)> {
        std::mem::take(&mut *TOLD.lock().unwrap())
    }

    /// An open menu is told of keys going down and their repeats, Tab
    /// with Shift held as the page before, a letter typed unless Ctrl is
    /// held, the numpad's divide as the search opened, the wheel's notches,
    /// a pad's new buttons, Y opening the search, and a pad's direction at
    /// once, again after a while held and then more often.
    #[test]
    fn tells_the_menu() {
        on_menu(Listener {
            open: always_open,
            press: note,
            texting: never,
        });
        assert!(open());
        let mut feed = Feed::default();
        let mut held = vec![false; key::KEYS];
        let strokes = [
            Stroke::Down(key::ESC),
            Stroke::Up(key::ESC),
            Stroke::Down(Key::scan(0x50, true)),
            Stroke::Down(Key::scan(0x50, true)),
        ];
        feed.keys(&strokes, &held, 0);
        assert_eq!(
            told(),
            [
                (Press::Back, false),
                (Press::Down, false),
                (Press::Down, false)
            ]
        );
        held[key::LSHIFT.index()] = true;
        feed.keys(&[Stroke::Down(key::TAB)], &held, 0);
        feed.keys(&[Stroke::Down(key::SPACE)], &held, 0);
        assert_eq!(
            told(),
            [(Press::PreviousPage, false), (Press::Letter(' '), false)]
        );
        feed.keys(&[Stroke::Down(Key::scan(0x1E, false))], &held, 0);
        let typed = told();
        assert!(
            matches!(typed.as_slice(), [(Press::Letter(c), false)] if c.is_ascii_lowercase()),
            "{typed:?}"
        );
        feed.keys(&[Stroke::Down(DIVIDE)], &held, 0);
        assert_eq!(told(), [(Press::Search, false)]);
        held[key::LCTRL.index()] = true;
        feed.keys(&[Stroke::Down(Key::scan(0x1E, false))], &held, 0);
        assert_eq!(told(), Vec::<(Press, bool)>::new());
        feed.mouse(&[], &[Key::WHEEL_UP, Key::WHEEL_DOWN], 0, true);
        feed.mouse(&[], &[Key::WHEEL_UP], 0, false);
        assert_eq!(
            told(),
            [(Press::Wheel(1), false), (Press::Wheel(-1), false)]
        );
        let a = Pad {
            buttons: pad::A,
            ..Pad::default()
        };
        feed.pad(&a, true, 0);
        feed.pad(&a, true, 10_000);
        assert_eq!(told(), [(Press::Accept, true)]);
        let y = Pad {
            buttons: pad::Y,
            ..Pad::default()
        };
        feed.pad(&y, true, 15_000);
        assert_eq!(told(), [(Press::Search, true)]);
        let down = Pad {
            buttons: pad::DOWN,
            ..Pad::default()
        };
        for now in [20_000, 300_000, 370_000, 400_000, 460_000, 549_000, 551_000] {
            feed.pad(&down, true, now);
        }
        assert_eq!(told(), [(Press::Down, true); 4]);
        feed.pad(&down, false, 600_000);
        assert_eq!(told(), Vec::<(Press, bool)>::new());
    }

    /// The arrows, Page Up and Down, Home and End, Enter of either kind,
    /// Esc and Backspace move through the menu; Tab turns the page, back
    /// with Shift; a letter types; other keys tell nothing.
    #[test]
    fn keys_move_through_the_menu() {
        assert_eq!(
            key_press(Key::scan(0x48, true), false, None),
            Some(Press::Up)
        );
        assert_eq!(
            key_press(Key::scan(0x51, true), false, None),
            Some(Press::PageDown)
        );
        assert_eq!(key_press(key::ENTER, false, None), Some(Press::Accept));
        assert_eq!(
            key_press(Key::scan(0x1C, true), false, None),
            Some(Press::Accept)
        );
        assert_eq!(key_press(key::ESC, false, None), Some(Press::Back));
        assert_eq!(
            key_press(Key::scan(0x0E, false), false, None),
            Some(Press::Erase)
        );
        assert_eq!(key_press(key::TAB, false, None), Some(Press::NextPage));
        assert_eq!(key_press(key::TAB, true, None), Some(Press::PreviousPage));
        assert_eq!(
            key_press(Key::scan(0x1E, false), false, Some('a')),
            Some(Press::Letter('a'))
        );
        assert_eq!(key_press(Key::scan(0x48, false), false, None), None);
        assert_eq!(key_press(key::F9, false, None), None);
    }

    /// The key the layout types the slash with opens the search, with
    /// Shift where the layout wants it and without where it does not;
    /// another key, or none in the layout, does not.
    #[test]
    fn the_slash_opens_the_search() {
        assert!(types_slash(0xBF, false, Some((0xBF, false))));
        assert!(!types_slash(0xBF, true, Some((0xBF, false))));
        assert!(types_slash(0x37, true, Some((0x37, true))));
        assert!(!types_slash(0x37, false, Some((0x37, true))));
        assert!(!types_slash(0x41, false, Some((0xBF, false))));
        assert!(!types_slash(0xBF, false, None));
    }

    /// Letters and figures type small; other keys type nothing.
    #[test]
    fn letters_type_small() {
        assert_eq!(letter_of(0x41), Some('a'));
        assert_eq!(letter_of(0x5A), Some('z'));
        assert_eq!(letter_of(0x37), Some('7'));
        assert_eq!(letter_of(0x0D), None);
        assert_eq!(letter_of(0xBD), None);
    }

    /// A pad's direction is the D-pad's, else the left stick's further
    /// axis pushed past half way.
    #[test]
    fn pads_point_directions() {
        let mut pad = Pad::default();
        assert_eq!(direction(&pad), None);
        pad.left_y = 0.8;
        assert_eq!(direction(&pad), Some(Press::Up));
        pad.left_x = -0.9;
        assert_eq!(direction(&pad), Some(Press::Left));
        pad.left_x = 0.3;
        pad.left_y = -0.4;
        assert_eq!(direction(&pad), None);
        pad.buttons = pad::RIGHT;
        assert_eq!(direction(&pad), Some(Press::Right));
    }

    /// View and Menu pressed together toggle the menu once, not while held;
    /// pressed further apart than [`CHORD_WINDOW`] they do not, and both
    /// sticks pressed never do, as they are the game's.
    #[test]
    fn view_and_menu_toggle_once() {
        let pad_of = |buttons: u32| Pad {
            buttons,
            ..Pad::default()
        };
        let both = pad_of(pad::VIEW | pad::MENU);
        let view = pad_of(pad::VIEW);
        let mut feed = Feed::default();
        assert!(!feed.toggles(&view, 0));
        feed.pad(&view, false, 0);
        assert!(feed.toggles(&both, 100_000));
        feed.pad(&both, false, 100_000);
        assert!(!feed.toggles(&both, 110_000));
        feed.pad(&Pad::default(), false, 120_000);
        assert!(feed.toggles(&both, 130_000));
        let mut late = Feed::default();
        late.pad(&view, false, 0);
        assert!(!late.toggles(&both, CHORD_WINDOW + 1));
        let sticks = pad_of(pad::LEFT_STICK | pad::RIGHT_STICK);
        assert!(!Feed::default().toggles(&sticks, 0));
    }

    /// While the menu is open the game gets a pad at rest; after it closes
    /// the buttons and triggers held then stay back until let go, the rest
    /// passing at once.
    #[test]
    fn keeps_held_buttons_after_closing() {
        let mut feed = Feed::default();
        let held = Pad {
            buttons: pad::B | pad::A,
            right_trigger: 0.9,
            left_x: 0.5,
            ..Pad::default()
        };
        assert_eq!(feed.pass(held, true), Pad::default());
        let closed = feed.pass(held, false);
        assert_eq!(closed.buttons, 0);
        assert!(closed.right_trigger.abs() < f32::EPSILON);
        assert!((closed.left_x - 0.5).abs() < f32::EPSILON);
        let a_only = Pad {
            buttons: pad::A | pad::X,
            right_trigger: 0.9,
            ..Pad::default()
        };
        assert_eq!(feed.pass(a_only, false).buttons, pad::X);
        let none = feed.pass(Pad::default(), false);
        assert_eq!(none.buttons, 0);
        let again = Pad {
            buttons: pad::B,
            right_trigger: 0.7,
            ..Pad::default()
        };
        let passed = feed.pass(again, false);
        assert_eq!(passed.buttons, pad::B);
        assert!((passed.right_trigger - 0.7).abs() < f32::EPSILON);
    }

    /// A place in the window is told in 65,536ths of its size; off it,
    /// none.
    #[test]
    fn places_in_fractions() {
        assert_eq!(fraction(0, 2560), Some(0));
        assert_eq!(fraction(1280, 2560), Some(32_768));
        assert_eq!(fraction(2559, 2560), Some(65_510));
        assert_eq!(fraction(2560, 2560), None);
        assert_eq!(fraction(-1, 2560), None);
        assert_eq!(fraction(5, 0), None);
    }
}
