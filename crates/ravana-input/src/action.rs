//! What a key can do: an action of the game, or one of Ravana's, and the
//! control of the pad it ends on.

use crate::native::Native;
use crate::pad;

/// A control of the pad: a button, a trigger, or one direction of a
/// stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Control {
    /// The A button.
    A,
    /// The B button.
    B,
    /// The X button.
    X,
    /// The Y button.
    Y,
    /// The left shoulder button.
    LeftShoulder,
    /// The right shoulder button.
    RightShoulder,
    /// The left trigger.
    LeftTrigger,
    /// The right trigger.
    RightTrigger,
    /// The left stick, pressed.
    LeftStickPress,
    /// The right stick, pressed.
    RightStickPress,
    /// The d-pad's up.
    Up,
    /// The d-pad's down.
    Down,
    /// The d-pad's left.
    Left,
    /// The d-pad's right.
    Right,
    /// The Menu button.
    Menu,
    /// The View button.
    View,
    /// The left stick pushed up.
    LeftStickUp,
    /// The left stick pushed down.
    LeftStickDown,
    /// The left stick pushed left.
    LeftStickLeft,
    /// The left stick pushed right.
    LeftStickRight,
    /// The right stick pushed up.
    RightStickUp,
    /// The right stick pushed down.
    RightStickDown,
    /// The right stick pushed left.
    RightStickLeft,
    /// The right stick pushed right.
    RightStickRight,
}

/// How many controls there are.
pub const CONTROLS: usize = 24;

/// Every control, in [`Control::index`] order.
pub const ALL_CONTROLS: [Control; CONTROLS] = [
    Control::A,
    Control::B,
    Control::X,
    Control::Y,
    Control::LeftShoulder,
    Control::RightShoulder,
    Control::LeftTrigger,
    Control::RightTrigger,
    Control::LeftStickPress,
    Control::RightStickPress,
    Control::Up,
    Control::Down,
    Control::Left,
    Control::Right,
    Control::Menu,
    Control::View,
    Control::LeftStickUp,
    Control::LeftStickDown,
    Control::LeftStickLeft,
    Control::LeftStickRight,
    Control::RightStickUp,
    Control::RightStickDown,
    Control::RightStickLeft,
    Control::RightStickRight,
];

/// A stick of the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stick {
    /// The left stick.
    Left,
    /// The right stick.
    Right,
}

impl Control {
    /// Its place among [`ALL_CONTROLS`].
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The pad's bit for it, when it is a button.
    #[must_use]
    pub const fn button(self) -> Option<u32> {
        let bit = match self {
            Self::A => pad::A,
            Self::B => pad::B,
            Self::X => pad::X,
            Self::Y => pad::Y,
            Self::LeftShoulder => pad::LEFT_SHOULDER,
            Self::RightShoulder => pad::RIGHT_SHOULDER,
            Self::LeftStickPress => pad::LEFT_STICK,
            Self::RightStickPress => pad::RIGHT_STICK,
            Self::Up => pad::UP,
            Self::Down => pad::DOWN,
            Self::Left => pad::LEFT,
            Self::Right => pad::RIGHT,
            Self::Menu => pad::MENU,
            Self::View => pad::VIEW,
            _ => return None,
        };
        Some(bit)
    }

    /// The stick and the direction it is pushed, right and up each -1, 0
    /// or 1, when it is a stick's direction.
    #[must_use]
    pub const fn stick(self) -> Option<(Stick, (i8, i8))> {
        let pushed = match self {
            Self::LeftStickUp => (Stick::Left, (0, 1)),
            Self::LeftStickDown => (Stick::Left, (0, -1)),
            Self::LeftStickLeft => (Stick::Left, (-1, 0)),
            Self::LeftStickRight => (Stick::Left, (1, 0)),
            Self::RightStickUp => (Stick::Right, (0, 1)),
            Self::RightStickDown => (Stick::Right, (0, -1)),
            Self::RightStickLeft => (Stick::Right, (-1, 0)),
            Self::RightStickRight => (Stick::Right, (1, 0)),
            _ => return None,
        };
        Some(pushed)
    }

    /// Whether it is a trigger.
    #[must_use]
    pub const fn is_trigger(self) -> bool {
        matches!(self, Self::LeftTrigger | Self::RightTrigger)
    }

    /// Its name as the pad prints it, for logs and `ravana controls`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::X => "X",
            Self::Y => "Y",
            Self::LeftShoulder => "LB",
            Self::RightShoulder => "RB",
            Self::LeftTrigger => "LT",
            Self::RightTrigger => "RT",
            Self::LeftStickPress => "LS",
            Self::RightStickPress => "RS",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Menu => "Menu",
            Self::View => "View",
            Self::LeftStickUp => "LS-Up",
            Self::LeftStickDown => "LS-Down",
            Self::LeftStickLeft => "LS-Left",
            Self::LeftStickRight => "LS-Right",
            Self::RightStickUp => "RS-Up",
            Self::RightStickDown => "RS-Down",
            Self::RightStickLeft => "RS-Left",
            Self::RightStickRight => "RS-Right",
        }
    }

    /// The four directions of `stick`: up, down, left, right.
    #[must_use]
    pub const fn directions(stick: Stick) -> [Self; 4] {
        match stick {
            Stick::Left => [
                Self::LeftStickUp,
                Self::LeftStickDown,
                Self::LeftStickLeft,
                Self::LeftStickRight,
            ],
            Stick::Right => [
                Self::RightStickUp,
                Self::RightStickDown,
                Self::RightStickLeft,
                Self::RightStickRight,
            ],
        }
    }
}

/// How long a button is held for a meaning: a press shorter than the
/// game's hold time, a longer one, or either when the button means one
/// thing however long it is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A short press.
    Tap,
    /// A long press.
    Hold,
}

/// Which presses of its control an action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The short press of a control that means something else held.
    Tap,
    /// The long press of a control that means something else tapped.
    Hold,
    /// Every press of a control with one meaning.
    Both,
}

/// What an action does on the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// Presses a button or pulls a trigger: its tap, its hold, or both.
    Press(Control, Side),
    /// Pushes a stick fully one way.
    Axis(Control),
    /// Halves how far keys push the left stick.
    Walk,
    /// Presses both sticks at once, as the special ability asks.
    Sticks,
    /// Hands the mouse back to the camera while it flies or steers.
    FreeLook,
    /// Hands the mouse to a pointer on the right stick while held, as on
    /// the wheels, for a dial, a lock or a reel.
    Pointer,
    /// Pulls a trigger partway while held: half at first each time, then
    /// as far as its trims move it.
    Squeeze(Control),
    /// Moves how far a trigger's squeeze pulls it while held: further
    /// where `true`, else less.
    Trim(Control, bool),
    /// Presses an action on the game's keyboard device, which no button of
    /// the pad presses alone.
    Native(Native),
    /// Nothing: its keys are swallowed.
    Nothing,
}

impl Target {
    /// The control it presses or pushes fully, if any: none for a squeeze
    /// or its trim, which pull a trigger partway beside its press.
    #[must_use]
    pub const fn control(self) -> Option<Control> {
        match self {
            Self::Press(control, _) | Self::Axis(control) => Some(control),
            Self::Walk
            | Self::Sticks
            | Self::FreeLook
            | Self::Pointer
            | Self::Squeeze(_)
            | Self::Trim(..)
            | Self::Native(_)
            | Self::Nothing => None,
        }
    }
}

/// An action as `ravana.toml` names it, with what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Action {
    /// Its name in `ravana.toml`.
    pub name: &'static str,
    /// What it does.
    pub target: Target,
}

/// The name in `ravana.toml` of the game's action `game`; `None` for one
/// Ravana does not know.
#[must_use]
pub fn named(game: &str) -> Option<&'static str> {
    let name = match game {
        "TOUCHPAD_CONDITIONAL" => "view",
        "HOLSTER" => "holster",
        "LOADOUT" => "loadout",
        "AIM" => "aim",
        "PHONE" => "phone",
        "PHONE_SCANNER" => "phone_scanner",
        "RADIO_TOGGLE" => "radio_toggle",
        "RADIO_MENU" => "radio_menu",
        "HUD" => "hud",
        "HUD_NAVIGATE" => "hud_navigate",
        "DETONATE" => "detonate",
        "SWITCH_CHARACTER" => "switch_character",
        "DUCK" | "DUCK_AIM" => "duck",
        "REST" => "rest",
        "PAUSE" => "pause",
        "COVER" => "cover",
        "ATTACK" => "attack",
        "ENTER_INTERACT" => "enter_interact",
        "JUMP" => "jump",
        "MELEE" | "MELEE_ATTACK" => "melee",
        "SPRINT" => "sprint",
        "TALK" => "talk",
        "LOOK_BEHIND" => "look_behind",
        "SCOPE_ZOOM_IN" => "zoom_in",
        "SCOPE_ZOOM_OUT" => "zoom_out",
        "SWITCH_SHOULDER" => "switch_shoulder",
        "QUICK_THROW" => "quick_throw",
        "QUICK_SWAP" => "quick_swap",
        "ACCURATE_AIM" => "accurate_aim",
        "VEHICLE_BRAKE" | "CYCLE_BRAKE" => "brake",
        "VEHICLE_ILO" => "ilo",
        "VEHICLE_INDICATE_LEFT" => "indicate_left",
        "VEHICLE_INDICATE_RIGHT" => "indicate_right",
        "VEHICLE_MENU" => "vehicle_menu",
        "VEHICLE_HORN" => "horn",
        "VEHICLE_ACCELERATE" => "accelerate",
        "VEHICLE_EXIT" => "exit",
        "VEHICLE_HEADLIGHTS" => "headlights",
        "VEHICLE_DUCK" => "vehicle_duck",
        "VEHICLE_HANDBRAKE" => "handbrake",
        "CYCLE_BRAKE_REAR" => "brake_rear",
        "CYCLE_BRAKE_FRONT" => "brake_front",
        "CYCLE_BRAKE_BELL" => "bell",
        "CYCLE_DISMOUNT" => "dismount",
        "CYCLE_BUNNYHOP" => "bunnyhop",
        "CYCLE_PEDAL_SPRINT" | "CYCLE_PEDAL" => "pedal",
        "CYCLE_SPRINT" => "pedal_fast",
        "AIRCRAFT_THROTTLE_UP" => "throttle_up",
        "AIRCRAFT_THROTTLE_DOWN" => "throttle_down",
        "AIRCRAFT_UNDERCARRIAGE" => "landing_gear",
        "AIRCRAFT_YAW_LEFT" => "yaw_left",
        "AIRCRAFT_YAW_RIGHT" => "yaw_right",
        "MELEE_LOCK_ON" => "lock_on",
        "MELEE_GRAPPLE" => "grapple",
        "MELEE_DODGE" => "dodge",
        "SWIM_STRAFE" => "strafe",
        "SWIM_DIVE" => "dive",
        "SWIM_SURFACE" => "surface",
        "SWIM_SPEED" => "swim_fast",
        "PARACHUTE_LEFT" => "brake_left",
        "PARACHUTE_RIGHT" => "brake_right",
        "PARACHUTE_OPEN" => "open",
        "PARACHUTE_DETACH" => "detach",
        _ => return None,
    };
    Some(name)
}

/// The names in `ravana.toml` of the four ways keys push the stick the
/// game's action `game` reads: up, down, left, right.
#[must_use]
pub fn stick_named(game: &str) -> Option<[&'static str; 4]> {
    let names = match game {
        "MOVE" => ["move_forward", "move_back", "move_left", "move_right"],
        "LOOK" => ["look_up", "look_down", "look_left", "look_right"],
        "VEHICLE_TURN" | "CYCLE_TURN" => ["lean_forward", "lean_back", "steer_left", "steer_right"],
        "AIRCRAFT_PITCH_ROLL" => ["pitch_forward", "pitch_back", "roll_left", "roll_right"],
        "PARACHUTE_TURN" => ["pitch_forward", "pitch_back", "steer_left", "steer_right"],
        _ => return None,
    };
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::{ALL_CONTROLS, CONTROLS, Control, Stick, named, stick_named};
    use crate::pad;

    /// Controls index themselves, buttons have the pad's bits and stick
    /// directions their sticks.
    #[test]
    fn controls_are_consistent() {
        assert_eq!(ALL_CONTROLS.len(), CONTROLS);
        for (index, control) in ALL_CONTROLS.iter().enumerate() {
            assert_eq!(control.index(), index);
            let kinds = usize::from(control.button().is_some())
                + usize::from(control.stick().is_some())
                + usize::from(control.is_trigger());
            assert_eq!(kinds, 1);
        }
        assert_eq!(Control::A.button(), Some(pad::A));
        assert_eq!(Control::RightStickPress.button(), Some(pad::RIGHT_STICK));
        assert_eq!(Control::LeftStickLeft.stick(), Some((Stick::Left, (-1, 0))));
        assert_eq!(
            Control::directions(Stick::Right)[1],
            Control::RightStickDown
        );
    }

    /// The game's actions have names, its sticks four of them, and an
    /// unknown action none.
    #[test]
    fn names_the_games_actions() {
        assert_eq!(named("VEHICLE_HANDBRAKE"), Some("handbrake"));
        assert_eq!(named("DUCK_AIM"), named("DUCK"));
        assert_eq!(
            stick_named("MOVE").map(|names| names[0]),
            Some("move_forward")
        );
        assert_eq!(named("NOT_AN_ACTION"), None);
        assert_eq!(stick_named("JUMP"), None);
    }
}
