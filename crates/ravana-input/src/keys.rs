//! The keyboard and mouse as a pad of their own: a table of bindings, each
//! a key or mouse button and what it drives on the pad, and the mouse's
//! motion on the right stick.

use crate::pad::{self, Pad};

/// What a key drives on the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// A button, held while the key is.
    Button(u32),
    /// The left trigger, pulled fully.
    LeftTrigger,
    /// The right trigger, pulled fully.
    RightTrigger,
    /// The left stick pushed fully: right and up each -1, 0 or 1.
    LeftStick(i8, i8),
    /// The right stick pushed fully.
    RightStick(i8, i8),
}

/// A key and what it drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// The Windows virtual-key code; the mouse's buttons are 1 (left), 2
    /// (right) and 4 (middle).
    pub key: u16,
    /// What it drives.
    pub control: Control,
}

/// A binding of `key` to `control`.
const fn bind(key: u16, control: Control) -> Binding {
    Binding { key, control }
}

/// The bindings Ravana starts with: Enter and Space for A, Esc and
/// Backspace for B, X and Y for themselves, Tab for View, P for Menu, Q and
/// E for the shoulders, the arrows for the d-pad and W A S D for the left
/// stick.
pub const DEFAULT_BINDINGS: [Binding; 18] = [
    bind(0x0D, Control::Button(pad::A)),
    bind(0x20, Control::Button(pad::A)),
    bind(0x1B, Control::Button(pad::B)),
    bind(0x08, Control::Button(pad::B)),
    bind(0x58, Control::Button(pad::X)),
    bind(0x59, Control::Button(pad::Y)),
    bind(0x09, Control::Button(pad::VIEW)),
    bind(0x50, Control::Button(pad::MENU)),
    bind(0x51, Control::Button(pad::LEFT_SHOULDER)),
    bind(0x45, Control::Button(pad::RIGHT_SHOULDER)),
    bind(0x26, Control::Button(pad::UP)),
    bind(0x28, Control::Button(pad::DOWN)),
    bind(0x25, Control::Button(pad::LEFT)),
    bind(0x27, Control::Button(pad::RIGHT)),
    bind(0x57, Control::LeftStick(0, 1)),
    bind(0x53, Control::LeftStick(0, -1)),
    bind(0x41, Control::LeftStick(-1, 0)),
    bind(0x44, Control::LeftStick(1, 0)),
];

/// How far the right stick moves for each count of mouse motion over one
/// poll of the devices.
pub const MOUSE_SENSITIVITY: f32 = 0.125;

/// The pad the keys `held` says are down drive under `bindings`, with the
/// mouse's `motion` (right and down) since the last poll on the right
/// stick, at `sensitivity` per count.
pub fn virtual_pad(
    bindings: &[Binding],
    held: impl Fn(u16) -> bool,
    motion: (i32, i32),
    sensitivity: f32,
) -> Pad {
    let mut pad = Pad::default();
    let (mut left, mut right) = ((0, 0), (0, 0));
    for binding in bindings.iter().filter(|binding| held(binding.key)) {
        match binding.control {
            Control::Button(button) => pad.buttons |= button,
            Control::LeftTrigger => pad.left_trigger = 1.0,
            Control::RightTrigger => pad.right_trigger = 1.0,
            Control::LeftStick(x, y) => left = (left.0 + i32::from(x), left.1 + i32::from(y)),
            Control::RightStick(x, y) => right = (right.0 + i32::from(x), right.1 + i32::from(y)),
        }
    }
    (pad.left_x, pad.left_y) = stick(left);
    let (x, y) = stick(right);
    let counts = |count: i32| f32::from(i16::try_from(count.clamp(-32_768, 32_767)).unwrap_or(0));
    pad.right_x = (x + counts(motion.0) * sensitivity).clamp(-1.0, 1.0);
    pad.right_y = (y - counts(motion.1) * sensitivity).clamp(-1.0, 1.0);
    pad
}

/// A stick pushed fully towards `direction`, its sign on each axis; a
/// diagonal reaches the stick's rim, not its corner.
fn stick(direction: (i32, i32)) -> (f32, f32) {
    let unit = |value: i32| f32::from(i8::try_from(value.signum()).unwrap_or(0));
    let (x, y) = (unit(direction.0), unit(direction.1));
    if x != 0.0 && y != 0.0 {
        (
            x * std::f32::consts::FRAC_1_SQRT_2,
            y * std::f32::consts::FRAC_1_SQRT_2,
        )
    } else {
        (x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::{Binding, Control, DEFAULT_BINDINGS, virtual_pad};
    use crate::pad::{self, Pad};

    /// The pad the default bindings make with `keys` down and no motion.
    fn with(keys: &[u16]) -> Pad {
        virtual_pad(&DEFAULT_BINDINGS, |key| keys.contains(&key), (0, 0), 0.125)
    }

    /// Keys press their buttons: Enter and Space are A, Esc and Backspace
    /// B, the arrows the d-pad.
    #[test]
    fn keys_press_buttons() {
        assert_eq!(with(&[0x0D]).buttons, pad::A);
        assert_eq!(with(&[0x20, 0x1B]).buttons, pad::A | pad::B);
        assert_eq!(with(&[0x08, 0x09]).buttons, pad::B | pad::VIEW);
        assert_eq!(with(&[0x26, 0x27]).buttons, pad::UP | pad::RIGHT);
        assert_eq!(with(&[]), Pad::default());
    }

    /// W A S D push the left stick fully, diagonals to the rim, and
    /// opposite keys cancel.
    #[test]
    fn letters_push_the_left_stick() {
        let up = with(&[0x57]);
        assert_eq!((up.left_x, up.left_y, up.buttons), (0.0, 1.0, 0));
        let diagonal = with(&[0x53, 0x44]);
        assert!((diagonal.left_x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((diagonal.left_y + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        let still = with(&[0x41, 0x44]);
        assert_eq!((still.left_x, still.left_y), (0.0, 0.0));
    }

    /// Mouse motion moves the right stick, down being down, up to its rim;
    /// triggers and the right stick can be bound too.
    #[test]
    fn the_mouse_moves_the_right_stick() {
        let pad = virtual_pad(&DEFAULT_BINDINGS, |_| false, (4, -2), 0.125);
        assert_eq!((pad.right_x, pad.right_y), (0.5, 0.25));
        let far = virtual_pad(&DEFAULT_BINDINGS, |_| false, (-100, 100), 0.125);
        assert_eq!((far.right_x, far.right_y), (-1.0, -1.0));
        let bindings = [
            Binding {
                key: 2,
                control: Control::LeftTrigger,
            },
            Binding {
                key: 1,
                control: Control::RightTrigger,
            },
            Binding {
                key: 0x4A,
                control: Control::RightStick(-1, 0),
            },
        ];
        let pad = virtual_pad(&bindings, |key| key == 1 || key == 0x4A, (0, 0), 0.125);
        assert_eq!(
            (pad.left_trigger, pad.right_trigger, pad.right_x),
            (0.0, 1.0, -1.0)
        );
    }
}
