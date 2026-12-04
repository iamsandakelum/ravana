//! A gamepad's state as the console's input system reports it: the
//! buttons held, the triggers from 0 to 1 and the sticks from -1 to 1, up
//! and right positive, laid out as `GameInputGamepadState`.

/// The Menu button.
pub const MENU: u32 = 0x1;

/// The View button.
pub const VIEW: u32 = 0x2;

/// The A button.
pub const A: u32 = 0x4;

/// The B button.
pub const B: u32 = 0x8;

/// The X button.
pub const X: u32 = 0x10;

/// The Y button.
pub const Y: u32 = 0x20;

/// The d-pad's up.
pub(crate) const UP: u32 = 0x40;

/// The d-pad's down.
pub(crate) const DOWN: u32 = 0x80;

/// The d-pad's left.
pub const LEFT: u32 = 0x100;

/// The d-pad's right.
pub const RIGHT: u32 = 0x200;

/// The left shoulder button.
pub const LEFT_SHOULDER: u32 = 0x400;

/// The right shoulder button.
pub const RIGHT_SHOULDER: u32 = 0x800;

/// The left stick, pressed.
pub const LEFT_STICK: u32 = 0x1000;

/// The right stick, pressed.
pub const RIGHT_STICK: u32 = 0x2000;

/// A gamepad's state.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pad {
    /// The buttons held.
    pub buttons: u32,
    /// The left trigger, 0 to 1.
    pub left_trigger: f32,
    /// The right trigger, 0 to 1.
    pub right_trigger: f32,
    /// The left stick's x, -1 to 1.
    pub left_x: f32,
    /// The left stick's y, -1 to 1, up positive.
    pub left_y: f32,
    /// The right stick's x, -1 to 1.
    pub right_x: f32,
    /// The right stick's y, -1 to 1, up positive.
    pub right_y: f32,
}

impl Pad {
    /// `self` and `other` at once: a button held on either is held, and
    /// each trigger and stick axis is the one pushed further.
    #[must_use]
    pub fn merged(self, other: Self) -> Self {
        let further = |a: f32, b: f32| if b.abs() > a.abs() { b } else { a };
        Self {
            buttons: self.buttons | other.buttons,
            left_trigger: further(self.left_trigger, other.left_trigger),
            right_trigger: further(self.right_trigger, other.right_trigger),
            left_x: further(self.left_x, other.left_x),
            left_y: further(self.left_y, other.left_y),
            right_x: further(self.right_x, other.right_x),
            right_y: further(self.right_y, other.right_y),
        }
    }
}

/// XInput's button bits and the console's they stand for.
const XINPUT_BUTTONS: [(u16, u32); 14] = [
    (0x0001, UP),
    (0x0002, DOWN),
    (0x0004, LEFT),
    (0x0008, RIGHT),
    (0x0010, MENU),
    (0x0020, VIEW),
    (0x0040, LEFT_STICK),
    (0x0080, RIGHT_STICK),
    (0x0100, LEFT_SHOULDER),
    (0x0200, RIGHT_SHOULDER),
    (0x1000, A),
    (0x2000, B),
    (0x4000, X),
    (0x8000, Y),
];

/// The pad an XInput controller reports as `buttons`, its triggers from 0
/// to 255 and its sticks from -32768 to 32767, up positive.
#[must_use]
pub fn from_xinput(buttons: u16, triggers: [u8; 2], sticks: [i16; 4]) -> Pad {
    let trigger = |value: u8| f32::from(value) / 255.0;
    let axis = |value: i16| (f32::from(value) / 32767.0).max(-1.0);
    Pad {
        buttons: XINPUT_BUTTONS
            .iter()
            .filter(|(bit, _)| buttons & bit != 0)
            .fold(0, |held, (_, button)| held | button),
        left_trigger: trigger(triggers[0]),
        right_trigger: trigger(triggers[1]),
        left_x: axis(sticks[0]),
        left_y: axis(sticks[1]),
        right_x: axis(sticks[2]),
        right_y: axis(sticks[3]),
    }
}

/// The button named `name`, as `RAVANA_PRESS` names them, any case.
#[must_use]
pub fn button_named(name: &str) -> Option<u32> {
    let button = match name.to_ascii_lowercase().as_str() {
        "menu" | "start" => MENU,
        "view" | "back" => VIEW,
        "a" => A,
        "b" => B,
        "x" => X,
        "y" => Y,
        "up" => UP,
        "down" => DOWN,
        "left" => LEFT,
        "right" => RIGHT,
        "lb" => LEFT_SHOULDER,
        "rb" => RIGHT_SHOULDER,
        "ls" => LEFT_STICK,
        "rs" => RIGHT_STICK,
        _ => return None,
    };
    Some(button)
}

#[cfg(test)]
mod tests {
    use super::{A, B, DOWN, MENU, Pad, RIGHT_SHOULDER, VIEW, button_named, from_xinput};

    /// The console's layout: 28 bytes.
    #[test]
    fn is_the_consoles_layout() {
        assert_eq!(size_of::<Pad>(), 28);
    }

    /// XInput's buttons map to the console's, triggers to 0 to 1 and
    /// sticks to -1 to 1, the lowest reading clamped.
    #[test]
    fn converts_xinput() {
        let pad = from_xinput(
            0x1000 | 0x0002 | 0x0010 | 0x0200,
            [255, 51],
            [32767, -32768, 0, -16384],
        );
        assert_eq!(pad.buttons, A | DOWN | MENU | RIGHT_SHOULDER);
        assert_eq!((pad.left_trigger, pad.right_trigger), (1.0, 0.2));
        assert_eq!((pad.left_x, pad.left_y, pad.right_x), (1.0, -1.0, 0.0));
        assert!((pad.right_y + 0.5).abs() < 1e-4);
    }

    /// Merged pads hold either's buttons and the axis pushed further.
    #[test]
    fn merges() {
        let one = Pad {
            buttons: A,
            left_x: 0.3,
            right_trigger: 0.5,
            ..Pad::default()
        };
        let two = Pad {
            buttons: B,
            left_x: -0.6,
            right_trigger: 0.25,
            ..Pad::default()
        };
        let both = one.merged(two);
        assert_eq!(both.buttons, A | B);
        assert_eq!((both.left_x, both.right_trigger), (-0.6, 0.5));
    }

    /// Buttons are named as on the pad, any case.
    #[test]
    fn names_buttons() {
        assert_eq!(button_named("a"), Some(A));
        assert_eq!(button_named("View"), Some(VIEW));
        assert_eq!(button_named("Start"), Some(MENU));
        assert_eq!(button_named("Z"), None);
    }
}
