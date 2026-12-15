//! The game's own pad layouts: for each layout the player can choose in
//! its settings and each situation it knows, what every place on the pad
//! does tapped and held, as the game's controls data lists them.

use crate::action::{Control, Stick};

/// A place on the pad the layouts name: a button, a trigger or a stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The View button.
    View,
    /// The left shoulder button.
    LeftShoulder,
    /// The left trigger.
    LeftTrigger,
    /// The d-pad's up.
    Up,
    /// The d-pad's left.
    Left,
    /// The d-pad's down.
    Down,
    /// The d-pad's right.
    Right,
    /// The left stick, pressed.
    LeftStickPress,
    /// The left stick.
    LeftStick,
    /// The Menu button.
    Menu,
    /// The right shoulder button.
    RightShoulder,
    /// The right trigger.
    RightTrigger,
    /// The Y button.
    Y,
    /// The X button.
    X,
    /// The B button.
    B,
    /// The A button.
    A,
    /// The right stick, pressed.
    RightStickPress,
    /// The right stick.
    RightStick,
}

impl Place {
    /// The control it is, unless it is a stick.
    #[must_use]
    pub const fn control(self) -> Option<Control> {
        let control = match self {
            Self::View => Control::View,
            Self::LeftShoulder => Control::LeftShoulder,
            Self::LeftTrigger => Control::LeftTrigger,
            Self::Up => Control::Up,
            Self::Left => Control::Left,
            Self::Down => Control::Down,
            Self::Right => Control::Right,
            Self::LeftStickPress => Control::LeftStickPress,
            Self::Menu => Control::Menu,
            Self::RightShoulder => Control::RightShoulder,
            Self::RightTrigger => Control::RightTrigger,
            Self::Y => Control::Y,
            Self::X => Control::X,
            Self::B => Control::B,
            Self::A => Control::A,
            Self::RightStickPress => Control::RightStickPress,
            Self::LeftStick | Self::RightStick => return None,
        };
        Some(control)
    }
}

/// What one place does in one situation: its action tapped and its
/// action held, by the game's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The place.
    pub place: Place,
    /// Its action tapped.
    pub tap: Option<&'static str>,
    /// Its action held.
    pub hold: Option<&'static str>,
}

/// A cell of `place`.
const fn cell(place: Place, tap: Option<&'static str>, hold: Option<&'static str>) -> Cell {
    Cell { place, tap, hold }
}

/// The layouts the game offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// The standard layout: sprint on A, jump on X, duck on the left
    /// stick.
    Standard,
    /// The experimental layout, the one a profile starts with: sprint on
    /// the left stick, jump on A, duck on B.
    #[default]
    Experimental,
    /// The experimental layout for the left-handed.
    LeftHanded,
}

impl Layout {
    /// Every layout, in the order Ravana takes one when the game's prompts
    /// fit more than one: the game's own first.
    pub const ALL: [Self; 3] = [Self::Experimental, Self::Standard, Self::LeftHanded];

    /// The layout `name` names in `ravana.toml`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "standard" => Some(Self::Standard),
            "experimental" => Some(Self::Experimental),
            "experimental-left" => Some(Self::LeftHanded),
            _ => None,
        }
    }

    /// Its name in `ravana.toml`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Experimental => "experimental",
            Self::LeftHanded => "experimental-left",
        }
    }

    /// Its bit in a set of layouts.
    #[must_use]
    pub const fn bit(self) -> u8 {
        match self {
            Self::Standard => 1,
            Self::Experimental => 2,
            Self::LeftHanded => 4,
        }
    }
}

/// The halves of the game's controls it chooses a layout for apart: on
/// foot, and in vehicles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// On foot, aiming, swimming, under a parachute and in a fist fight.
    OnFoot,
    /// Driving, riding a bicycle and flying.
    Vehicle,
}

impl Family {
    /// Both halves.
    pub const ALL: [Self; 2] = [Self::OnFoot, Self::Vehicle];

    /// The half `situation` belongs to.
    #[must_use]
    pub const fn of(situation: Situation) -> Self {
        match situation {
            Situation::Vehicle | Situation::Bicycle | Situation::Aircraft => Self::Vehicle,
            Situation::OnFoot
            | Situation::OnFootAim
            | Situation::Melee
            | Situation::Swimming
            | Situation::Parachute => Self::OnFoot,
        }
    }

    /// Its place among [`Family::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The half in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::OnFoot => "on foot",
            Self::Vehicle => "in vehicles",
        }
    }
}

/// The situations the game's layouts tell apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Situation {
    /// On foot.
    OnFoot,
    /// On foot, aiming.
    OnFootAim,
    /// Driving a car, boat or motorbike.
    Vehicle,
    /// Riding a bicycle.
    Bicycle,
    /// Flying.
    Aircraft,
    /// In a fist fight.
    Melee,
    /// Swimming.
    Swimming,
    /// Under a parachute.
    Parachute,
}

/// The controls of the pad's sixteen button sources, in the game's order
/// from its first button source.
pub(crate) const BUTTON_SOURCES: [Control; 16] = [
    Control::Up,
    Control::Right,
    Control::Down,
    Control::Left,
    Control::Y,
    Control::B,
    Control::A,
    Control::X,
    Control::LeftShoulder,
    Control::LeftTrigger,
    Control::LeftStickPress,
    Control::RightShoulder,
    Control::RightTrigger,
    Control::RightStickPress,
    Control::View,
    Control::Menu,
];

/// The one control of `buttons`, a bit each in [`BUTTON_SOURCES`] order,
/// when exactly one is set.
#[must_use]
pub(crate) fn single_button(buttons: u16) -> Option<Control> {
    if !buttons.is_power_of_two() {
        return None;
    }
    BUTTON_SOURCES
        .get(usize::try_from(buttons.trailing_zeros()).ok()?)
        .copied()
}

/// The game's inputs whose buttons tell its layouts apart, by the hash of
/// each input's name, with the situation and the action by the layouts'
/// own name that the input is in them: on foot sprinting, jumping,
/// ducking, entering, taking cover, attacking and aiming; at the wheel
/// accelerating, braking, the handbrake, the horn, getting out, the
/// headlights and ducking.
pub(crate) const TELLING: [(u32, Situation, &str); 14] = [
    (0x8FFC_75D6, Situation::OnFoot, "SPRINT"),
    (0xD9D0_E1C0, Situation::OnFoot, "JUMP"),
    (0xDB09_6B85, Situation::OnFoot, "DUCK"),
    (0xCEFD_9220, Situation::OnFoot, "ENTER_INTERACT"),
    (0xDE79_4E3E, Situation::OnFoot, "COVER"),
    (0x07CE_1E61, Situation::OnFoot, "ATTACK"),
    (0xF84F_A74F, Situation::OnFoot, "AIM"),
    (0x5B9F_D4E2, Situation::Vehicle, "VEHICLE_ACCELERATE"),
    (0x6E1F_639B, Situation::Vehicle, "VEHICLE_BRAKE"),
    (0x65D2_4C98, Situation::Vehicle, "VEHICLE_HANDBRAKE"),
    (0x63A0_D258, Situation::Vehicle, "VEHICLE_HORN"),
    (0xFEFA_B9B4, Situation::Vehicle, "VEHICLE_EXIT"),
    (0xF130_1666, Situation::Vehicle, "VEHICLE_HEADLIGHTS"),
    (0x5B36_90F2, Situation::Vehicle, "VEHICLE_DUCK"),
];

/// A boat's own inputs that tell the vehicle layouts apart in place of a
/// car's, by the hash of each input's name, with the layouts' action each
/// is in them: its accelerate, its brake and its attack; a boat has no
/// handbrake.
const BOAT_TELLING: [(u32, &str); 3] = [
    (0xB341_E812, "VEHICLE_ACCELERATE"),
    (0x428D_5F39, "VEHICLE_BRAKE"),
    (0x6866_FA3A, "ATTACK"),
];

/// The inputs that tell the game's layouts apart in `situation`, by the
/// hash of each input's name, with the layouts' action each is in them; at
/// the wheel of a boat, `boat`, the boat's own accelerate, brake and attack
/// in place of a car's accelerate, brake and handbrake.
#[must_use]
pub(crate) fn telling(situation: Situation, boat: bool) -> Vec<(u32, &'static str)> {
    let common = TELLING
        .iter()
        .filter(|(_, at, _)| *at == situation)
        .map(|(hash, _, action)| (*hash, *action));
    if !(boat && situation == Situation::Vehicle) {
        return common.collect();
    }
    common
        .filter(|(_, action)| {
            !matches!(
                *action,
                "VEHICLE_ACCELERATE" | "VEHICLE_BRAKE" | "VEHICLE_HANDBRAKE"
            )
        })
        .chain(BOAT_TELLING)
        .collect()
}

/// Whether `layout` places `action` of `situation` on one of `buttons`, a
/// bit each in [`BUTTON_SOURCES`] order: true when no button reads it or
/// the layout does not place it, as neither says anything of the layout.
fn places(layout: Layout, situation: Situation, action: &str, buttons: u16) -> bool {
    if buttons == 0 {
        return true;
    }
    let mut placed = cells(layout, situation)
        .iter()
        .filter(|cell| cell.tap == Some(action) || cell.hold == Some(action))
        .filter_map(|cell| cell.place.control())
        .peekable();
    if placed.peek().is_none() {
        return true;
    }
    placed.any(|control| {
        BUTTON_SOURCES
            .iter()
            .position(|known| *known == control)
            .is_some_and(|bit| buttons & (1 << bit) != 0)
    })
}

/// The layouts, as bits of [`Layout::bit`], that place every action of
/// `seen` in `situation` on a button the game reads it on: each an action
/// by the layouts' own name and the buttons the game reads its input on
/// alone, a bit each in [`BUTTON_SOURCES`] order.
#[must_use]
pub(crate) fn fitting(situation: Situation, seen: &[(&str, u16)]) -> u8 {
    Layout::ALL
        .into_iter()
        .filter(|layout| {
            seen.iter()
                .all(|(action, buttons)| places(*layout, situation, action, *buttons))
        })
        .fold(0, |bits, layout| bits | layout.bit())
}

/// The stick the game turns its camera with in `situation` under
/// `layout`: the one whose place looks, the left one in the left-handed
/// layout; the right one where no place looks.
#[must_use]
pub(crate) fn look_stick(layout: Layout, situation: Situation) -> Stick {
    let looks_left = cells(layout, situation)
        .iter()
        .any(|cell| cell.place == Place::LeftStick && cell.tap == Some("LOOK"));
    if looks_left {
        Stick::Left
    } else {
        Stick::Right
    }
}

/// The trigger the game aims with in `situation` under `layout`: the one
/// whose place aims, held or tapped, the right one in the left-handed
/// layout; the left one where no trigger aims.
#[must_use]
pub(crate) fn aim_trigger(layout: Layout, situation: Situation) -> Control {
    cells(layout, situation)
        .iter()
        .filter(|cell| cell.tap == Some("AIM") || cell.hold == Some("AIM"))
        .find_map(|cell| cell.place.control().filter(|control| control.is_trigger()))
        .unwrap_or(Control::LeftTrigger)
}

/// What every place does in `situation` under `layout`.
#[must_use]
pub const fn cells(layout: Layout, situation: Situation) -> &'static [Cell] {
    match (layout, situation) {
        (Layout::Standard, Situation::OnFoot) => STANDARD_ON_FOOT,
        (Layout::Standard, Situation::OnFootAim) => STANDARD_ON_FOOT_AIM,
        (Layout::Standard, Situation::Vehicle) => STANDARD_VEHICLE,
        (Layout::Standard, Situation::Bicycle) => STANDARD_BICYCLE,
        (Layout::Standard, Situation::Aircraft) => STANDARD_AIRCRAFT,
        (Layout::Standard, Situation::Melee) => STANDARD_MELEE,
        (Layout::Standard, Situation::Swimming) => STANDARD_SWIMMING,
        (Layout::Standard, Situation::Parachute) => STANDARD_PARACHUTE,
        (Layout::Experimental, Situation::OnFoot) => EXPERIMENTAL_ON_FOOT,
        (Layout::Experimental, Situation::OnFootAim) => EXPERIMENTAL_ON_FOOT_AIM,
        (Layout::Experimental, Situation::Vehicle) => EXPERIMENTAL_VEHICLE,
        (Layout::Experimental, Situation::Bicycle) => EXPERIMENTAL_BICYCLE,
        (Layout::Experimental, Situation::Aircraft) => EXPERIMENTAL_AIRCRAFT,
        (Layout::Experimental, Situation::Melee) => EXPERIMENTAL_MELEE,
        (Layout::Experimental, Situation::Swimming) => EXPERIMENTAL_SWIMMING,
        (Layout::Experimental, Situation::Parachute) => EXPERIMENTAL_PARACHUTE,
        (Layout::LeftHanded, Situation::OnFoot) => LEFT_HANDED_ON_FOOT,
        (Layout::LeftHanded, Situation::OnFootAim) => LEFT_HANDED_ON_FOOT_AIM,
        (Layout::LeftHanded, Situation::Vehicle) => LEFT_HANDED_VEHICLE,
        (Layout::LeftHanded, Situation::Bicycle) => LEFT_HANDED_BICYCLE,
        (Layout::LeftHanded, Situation::Aircraft) => LEFT_HANDED_AIRCRAFT,
        (Layout::LeftHanded, Situation::Melee) => LEFT_HANDED_MELEE,
        (Layout::LeftHanded, Situation::Swimming) => LEFT_HANDED_SWIMMING,
        (Layout::LeftHanded, Situation::Parachute) => LEFT_HANDED_PARACHUTE,
    }
}

/// The cell of `place` in `situation` under `layout`, if it is listed.
#[must_use]
pub fn cell_at(layout: Layout, situation: Situation, place: Place) -> Option<&'static Cell> {
    cells(layout, situation)
        .iter()
        .find(|cell| cell.place == place)
}

/// The standard layout, on foot.
const STANDARD_ON_FOOT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("AIM")),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, Some("DETONATE"), Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, Some("DUCK"), Some("REST")),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("COVER"), None),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("ENTER_INTERACT"), None),
    cell(Place::X, Some("JUMP"), None),
    cell(Place::B, Some("MELEE"), None),
    cell(Place::A, Some("SPRINT"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, on foot while aiming.
const STANDARD_ON_FOOT_AIM: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("AIM")),
    cell(Place::Up, Some("SCOPE_ZOOM_IN"), None),
    cell(Place::Left, Some("SWITCH_SHOULDER"), None),
    cell(Place::Down, Some("SCOPE_ZOOM_OUT"), None),
    cell(Place::Right, Some("DETONATE"), None),
    cell(Place::LeftStickPress, Some("DUCK_AIM"), None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("COVER"), Some("QUICK_THROW")),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("QUICK_SWAP"), None),
    cell(Place::X, Some("JUMP"), None),
    cell(Place::B, Some("MELEE"), None),
    cell(Place::A, Some("SPRINT"), None),
    cell(Place::RightStickPress, Some("ACCURATE_AIM"), None),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, driving a car, boat or motorbike.
const STANDARD_VEHICLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("VEHICLE_BRAKE"), None),
    cell(Place::Up, Some("PHONE"), Some("VEHICLE_ILO")),
    cell(
        Place::Left,
        Some("VEHICLE_INDICATE_LEFT"),
        Some("VEHICLE_MENU"),
    ),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(
        Place::Right,
        Some("VEHICLE_INDICATE_RIGHT"),
        Some("SWITCH_CHARACTER"),
    ),
    cell(Place::LeftStickPress, Some("VEHICLE_HORN"), None),
    cell(Place::LeftStick, Some("VEHICLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("VEHICLE_ACCELERATE"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("VEHICLE_HEADLIGHTS"), Some("VEHICLE_DUCK")),
    cell(Place::B, Some("MELEE"), None),
    cell(Place::A, Some("VEHICLE_HANDBRAKE"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, riding a bicycle.
const STANDARD_BICYCLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("CYCLE_BRAKE_REAR"), None),
    cell(Place::Up, None, Some("VEHICLE_ILO")),
    cell(Place::Left, None, None),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, Some("CYCLE_BRAKE_BELL"), None),
    cell(Place::LeftStick, Some("CYCLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("CYCLE_BRAKE_FRONT"), None),
    cell(Place::Y, Some("CYCLE_DISMOUNT"), None),
    cell(Place::X, Some("CYCLE_BUNNYHOP"), None),
    cell(Place::B, Some("MELEE"), None),
    cell(Place::A, Some("CYCLE_PEDAL_SPRINT"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, flying.
const STANDARD_AIRCRAFT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, None, Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("AIRCRAFT_THROTTLE_DOWN"), None),
    cell(Place::Up, Some("PHONE"), None),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("VEHICLE_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(
        Place::Right,
        Some("SWITCH_CHARACTER"),
        Some("SWITCH_CHARACTER"),
    ),
    cell(Place::LeftStickPress, Some("AIRCRAFT_UNDERCARRIAGE"), None),
    cell(Place::LeftStick, Some("AIRCRAFT_PITCH_ROLL"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("AIRCRAFT_THROTTLE_UP"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("AIRCRAFT_YAW_LEFT"), None),
    cell(Place::B, Some("AIRCRAFT_YAW_RIGHT"), None),
    cell(Place::A, None, None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, in a fist fight.
const STANDARD_MELEE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, None, None),
    cell(Place::LeftTrigger, None, Some("MELEE_LOCK_ON")),
    cell(Place::Up, None, None),
    cell(Place::Left, None, None),
    cell(Place::Down, None, None),
    cell(Place::Right, None, None),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, None, None),
    cell(Place::RightTrigger, Some("MELEE_GRAPPLE"), None),
    cell(Place::Y, None, None),
    cell(Place::X, Some("MELEE_DODGE"), None),
    cell(Place::B, Some("MELEE_ATTACK"), None),
    cell(Place::A, None, None),
    cell(Place::RightStickPress, None, None),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, swimming.
const STANDARD_SWIMMING: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("SWIM_STRAFE")),
    cell(Place::Up, None, None),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("SWIM_DIVE"), None),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, None, None),
    cell(Place::X, Some("SWIM_SURFACE"), None),
    cell(Place::B, Some("MELEE"), None),
    cell(Place::A, Some("SWIM_SPEED"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The standard layout, under a parachute.
const STANDARD_PARACHUTE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("PARACHUTE_LEFT"), None),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("PARACHUTE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("PARACHUTE_RIGHT"), None),
    cell(Place::Y, Some("PARACHUTE_DETACH"), None),
    cell(Place::X, None, None),
    cell(Place::B, None, None),
    cell(Place::A, Some("PARACHUTE_OPEN"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, on foot.
const EXPERIMENTAL_ON_FOOT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("AIM")),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, Some("DETONATE"), Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, Some("SPRINT"), None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("COVER"), None),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("ENTER_INTERACT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("DUCK"), Some("REST")),
    cell(Place::A, Some("JUMP"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, on foot while aiming.
const EXPERIMENTAL_ON_FOOT_AIM: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("AIM")),
    cell(Place::Up, Some("SCOPE_ZOOM_IN"), None),
    cell(Place::Left, Some("SWITCH_SHOULDER"), None),
    cell(Place::Down, Some("SCOPE_ZOOM_OUT"), None),
    cell(Place::Right, Some("DETONATE"), None),
    cell(Place::LeftStickPress, Some("SPRINT"), None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("COVER"), Some("QUICK_THROW")),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("QUICK_SWAP"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("DUCK_AIM"), None),
    cell(Place::A, Some("TALK"), None),
    cell(Place::RightStickPress, Some("ACCURATE_AIM"), None),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, driving a car, boat or motorbike.
const EXPERIMENTAL_VEHICLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("VEHICLE_BRAKE"), None),
    cell(Place::Up, Some("PHONE"), Some("VEHICLE_ILO")),
    cell(
        Place::Left,
        Some("VEHICLE_INDICATE_LEFT"),
        Some("VEHICLE_MENU"),
    ),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(
        Place::Right,
        Some("VEHICLE_INDICATE_RIGHT"),
        Some("SWITCH_CHARACTER"),
    ),
    cell(Place::LeftStickPress, Some("VEHICLE_HORN"), None),
    cell(Place::LeftStick, Some("VEHICLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("VEHICLE_ACCELERATE"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("VEHICLE_HEADLIGHTS"), Some("VEHICLE_DUCK")),
    cell(Place::A, Some("VEHICLE_HANDBRAKE"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, riding a bicycle.
const EXPERIMENTAL_BICYCLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("CYCLE_BRAKE"), None),
    cell(Place::Up, Some("PHONE"), Some("VEHICLE_ILO")),
    cell(Place::Left, None, None),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, Some("CYCLE_BRAKE_BELL"), None),
    cell(Place::LeftStick, Some("CYCLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("CYCLE_PEDAL"), None),
    cell(Place::Y, Some("CYCLE_DISMOUNT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("CYCLE_BUNNYHOP"), None),
    cell(Place::A, Some("CYCLE_SPRINT"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, flying.
const EXPERIMENTAL_AIRCRAFT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("AIRCRAFT_THROTTLE_DOWN"), None),
    cell(Place::Up, Some("PHONE"), None),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("VEHICLE_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, Some("AIRCRAFT_UNDERCARRIAGE"), None),
    cell(Place::LeftStick, Some("AIRCRAFT_PITCH_ROLL"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("AIRCRAFT_THROTTLE_UP"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("AIRCRAFT_YAW_LEFT"), None),
    cell(Place::B, Some("AIRCRAFT_YAW_RIGHT"), None),
    cell(Place::A, None, None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, swimming.
const EXPERIMENTAL_SWIMMING: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, None, Some("SWIM_STRAFE")),
    cell(Place::Up, None, None),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::LeftStickPress, Some("SWIM_SPEED"), None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("SWIM_DIVE"), None),
    cell(Place::RightTrigger, Some("ATTACK"), None),
    cell(Place::Y, None, None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, None, None),
    cell(Place::A, Some("SWIM_SURFACE"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, in a fist fight.
const EXPERIMENTAL_MELEE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, None, None),
    cell(Place::LeftTrigger, None, Some("MELEE_LOCK_ON")),
    cell(Place::Up, None, None),
    cell(Place::Left, None, None),
    cell(Place::Right, None, None),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, None, None),
    cell(Place::RightTrigger, Some("MELEE_GRAPPLE"), None),
    cell(Place::Y, None, None),
    cell(Place::X, Some("MELEE_ATTACK"), None),
    cell(Place::B, None, None),
    cell(Place::A, Some("MELEE_DODGE"), None),
    cell(Place::RightStickPress, None, None),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental layout, under a parachute.
const EXPERIMENTAL_PARACHUTE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::LeftTrigger, Some("PARACHUTE_LEFT"), None),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("PARACHUTE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, Some("ATTACK"), None),
    cell(Place::RightTrigger, Some("PARACHUTE_RIGHT"), None),
    cell(Place::Y, Some("PARACHUTE_DETACH"), None),
    cell(Place::X, None, None),
    cell(Place::B, None, None),
    cell(Place::A, Some("PARACHUTE_OPEN"), None),
    cell(Place::RightStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::RightStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, on foot.
const LEFT_HANDED_ON_FOOT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, None, Some("AIM")),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD")),
    cell(Place::Right, Some("DETONATE"), Some("SWITCH_CHARACTER")),
    cell(Place::RightStickPress, Some("SPRINT"), None),
    cell(Place::RightStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("COVER"), None),
    cell(Place::LeftTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("ENTER_INTERACT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("DUCK"), Some("REST")),
    cell(Place::A, Some("JUMP"), None),
    cell(Place::LeftStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, on foot while aiming.
const LEFT_HANDED_ON_FOOT_AIM: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, Some("AIM"), Some("AIM")),
    cell(Place::Up, Some("SCOPE_ZOOM_IN"), None),
    cell(Place::Left, Some("SWITCH_SHOULDER"), None),
    cell(Place::Down, Some("SCOPE_ZOOM_OUT"), None),
    cell(Place::Right, Some("DETONATE"), None),
    cell(Place::RightStickPress, Some("SPRINT"), None),
    cell(Place::RightStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("COVER"), Some("QUICK_THROW")),
    cell(Place::LeftTrigger, Some("ATTACK"), None),
    cell(Place::Y, Some("QUICK_SWAP"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("DUCK_AIM"), None),
    cell(Place::A, Some("TALK"), None),
    cell(Place::LeftStickPress, Some("ACCURATE_AIM"), None),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, driving a car, boat or motorbike.
const LEFT_HANDED_VEHICLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, Some("VEHICLE_BRAKE"), None),
    cell(Place::Up, Some("PHONE"), Some("VEHICLE_ILO")),
    cell(
        Place::Left,
        Some("VEHICLE_INDICATE_LEFT"),
        Some("VEHICLE_MENU"),
    ),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(
        Place::Right,
        Some("VEHICLE_INDICATE_RIGHT"),
        Some("SWITCH_CHARACTER"),
    ),
    cell(Place::RightStickPress, Some("VEHICLE_HORN"), None),
    cell(Place::RightStick, Some("VEHICLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("ATTACK"), None),
    cell(Place::LeftTrigger, Some("VEHICLE_ACCELERATE"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("VEHICLE_HEADLIGHTS"), Some("VEHICLE_DUCK")),
    cell(Place::A, Some("VEHICLE_HANDBRAKE"), None),
    cell(Place::LeftStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, riding a bicycle.
const LEFT_HANDED_BICYCLE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, Some("CYCLE_BRAKE"), None),
    cell(Place::Up, None, Some("VEHICLE_ILO")),
    cell(Place::Left, None, None),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::RightStickPress, Some("CYCLE_SPRINT"), None),
    cell(Place::RightStick, Some("CYCLE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("ATTACK"), None),
    cell(Place::LeftTrigger, Some("CYCLE_PEDAL"), None),
    cell(Place::Y, Some("CYCLE_DISMOUNT"), None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, Some("CYCLE_BUNNYHOP"), None),
    cell(Place::A, Some("CYCLE_BRAKE_BELL"), None),
    cell(Place::LeftStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, flying.
const LEFT_HANDED_AIRCRAFT: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, Some("AIRCRAFT_THROTTLE_DOWN"), None),
    cell(Place::Up, Some("PHONE"), None),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("VEHICLE_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::RightStickPress, Some("AIRCRAFT_UNDERCARRIAGE"), None),
    cell(Place::RightStick, Some("AIRCRAFT_PITCH_ROLL"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("ATTACK"), None),
    cell(Place::LeftTrigger, Some("AIRCRAFT_THROTTLE_UP"), None),
    cell(Place::Y, Some("VEHICLE_EXIT"), None),
    cell(Place::X, Some("AIRCRAFT_YAW_LEFT"), None),
    cell(Place::B, Some("AIRCRAFT_YAW_RIGHT"), None),
    cell(Place::A, None, None),
    cell(Place::LeftStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, in a fist fight.
const LEFT_HANDED_MELEE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::LeftShoulder, None, None),
    cell(Place::LeftTrigger, Some("MELEE_GRAPPLE"), None),
    cell(Place::Up, None, None),
    cell(Place::Left, None, None),
    cell(Place::Right, None, None),
    cell(Place::LeftStickPress, None, None),
    cell(Place::LeftStick, Some("LOOK"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::RightShoulder, None, None),
    cell(Place::RightTrigger, None, Some("MELEE_LOCK_ON")),
    cell(Place::Y, None, None),
    cell(Place::X, Some("MELEE_ATTACK"), None),
    cell(Place::B, None, None),
    cell(Place::A, Some("MELEE_DODGE"), None),
    cell(Place::RightStickPress, None, None),
    cell(Place::RightStick, Some("MOVE"), None),
];

/// The experimental left-handed layout, swimming.
const LEFT_HANDED_SWIMMING: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(
        Place::RightTrigger,
        Some("SWIM_STRAFE"),
        Some("SWIM_STRAFE"),
    ),
    cell(Place::Up, None, None),
    cell(Place::Left, None, Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::RightStickPress, Some("SWIM_SPEED"), None),
    cell(Place::RightStick, Some("MOVE"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("SWIM_DIVE"), None),
    cell(Place::LeftTrigger, Some("ATTACK"), None),
    cell(Place::Y, None, None),
    cell(Place::X, Some("MELEE"), None),
    cell(Place::B, None, None),
    cell(Place::A, Some("SWIM_SURFACE"), None),
    cell(
        Place::LeftStickPress,
        Some("LOOK_BEHIND"),
        Some("LOOK_BEHIND"),
    ),
    cell(Place::LeftStick, Some("LOOK"), None),
];

/// The experimental left-handed layout, under a parachute.
const LEFT_HANDED_PARACHUTE: &[Cell] = &[
    cell(Place::View, Some("TOUCHPAD_CONDITIONAL"), None),
    cell(Place::RightShoulder, Some("HOLSTER"), Some("LOADOUT")),
    cell(Place::RightTrigger, Some("PARACHUTE_LEFT"), None),
    cell(Place::Up, Some("PHONE"), Some("PHONE_SCANNER")),
    cell(Place::Left, Some("RADIO_TOGGLE"), Some("RADIO_MENU")),
    cell(Place::Down, Some("HUD"), Some("HUD_NAVIGATE")),
    cell(Place::Right, None, Some("SWITCH_CHARACTER")),
    cell(Place::RightStickPress, None, None),
    cell(Place::RightStick, Some("PARACHUTE_TURN"), None),
    cell(Place::Menu, Some("PAUSE"), None),
    cell(Place::LeftShoulder, Some("ATTACK"), None),
    cell(Place::LeftTrigger, Some("PARACHUTE_RIGHT"), None),
    cell(Place::Y, Some("PARACHUTE_DETACH"), None),
    cell(Place::X, None, None),
    cell(Place::B, None, None),
    cell(Place::A, Some("PARACHUTE_OPEN"), None),
    cell(Place::LeftStickPress, None, Some("LOOK_BEHIND")),
    cell(Place::LeftStick, Some("LOOK"), None),
];
#[cfg(test)]
mod tests {
    use super::{Layout, Place, Situation, aim_trigger, cell_at, cells, look_stick};
    use crate::action::{Control, Stick};

    /// Every situation of every layout lists each place at most once.
    #[test]
    fn places_are_unique() {
        for layout in [Layout::Standard, Layout::Experimental, Layout::LeftHanded] {
            for situation in [
                Situation::OnFoot,
                Situation::OnFootAim,
                Situation::Vehicle,
                Situation::Bicycle,
                Situation::Aircraft,
                Situation::Melee,
                Situation::Swimming,
                Situation::Parachute,
            ] {
                let cells = cells(layout, situation);
                assert!(cells.len() >= 17);
                for (index, cell) in cells.iter().enumerate() {
                    assert!(
                        cells[index + 1..]
                            .iter()
                            .all(|other| other.place != cell.place)
                    );
                }
            }
        }
    }

    /// A few cells, as the game's data has them.
    #[test]
    fn known_cells() {
        let at = |situation, place| cell_at(Layout::Standard, situation, place).unwrap();
        assert_eq!(at(Situation::OnFoot, Place::A).tap, Some("SPRINT"));
        assert_eq!(
            at(Situation::OnFoot, Place::LeftShoulder).hold,
            Some("LOADOUT")
        );
        assert_eq!(
            at(Situation::OnFootAim, Place::RightShoulder).hold,
            Some("QUICK_THROW")
        );
        assert_eq!(
            at(Situation::Vehicle, Place::A).tap,
            Some("VEHICLE_HANDBRAKE")
        );
        assert_eq!(at(Situation::Vehicle, Place::X).hold, Some("VEHICLE_DUCK"));
        assert_eq!(
            at(Situation::Aircraft, Place::B).tap,
            Some("AIRCRAFT_YAW_RIGHT")
        );
        assert_eq!(
            at(Situation::Parachute, Place::A).tap,
            Some("PARACHUTE_OPEN")
        );
        assert_eq!(at(Situation::OnFoot, Place::RightStickPress).tap, None);
        let left = cell_at(Layout::LeftHanded, Situation::OnFoot, Place::RightStick).unwrap();
        assert_eq!(left.tap, Some("MOVE"));
    }

    /// The buttons of the pad `controls` name, as the game's sources order
    /// them.
    fn buttons(controls: &[Control]) -> u16 {
        controls
            .iter()
            .map(|control| {
                let bit = super::BUTTON_SOURCES
                    .iter()
                    .position(|known| known == control)
                    .unwrap();
                1 << bit
            })
            .fold(0, |all, bit| all | bit)
    }

    /// The game's live buttons tell its layout: on foot, sprint on A, jump
    /// on X and duck on the left stick are the standard layout's, sprint on
    /// the left stick the experimental's, sprint on the right stick and aim
    /// on the right trigger the left-handed one's; at the wheel, the
    /// headlights on X are the standard's and on B the experimental's and
    /// the left-handed's; a button no layout has, or nothing read, says
    /// nothing; a button read beside others counts.
    #[test]
    fn the_live_buttons_tell_the_layout() {
        use super::fitting;
        let foot = |seen: &[(&str, &[Control])]| {
            let seen: Vec<(&str, u16)> = seen
                .iter()
                .map(|(action, controls)| (*action, buttons(controls)))
                .collect();
            fitting(Situation::OnFoot, &seen)
        };
        let standard: [(&str, &[Control]); 7] = [
            ("SPRINT", &[Control::A]),
            ("JUMP", &[Control::X]),
            ("DUCK", &[Control::LeftStickPress]),
            ("ENTER_INTERACT", &[Control::Y]),
            ("COVER", &[Control::RightShoulder]),
            ("ATTACK", &[Control::RightTrigger]),
            ("AIM", &[Control::LeftTrigger]),
        ];
        assert_eq!(foot(&standard), Layout::Standard.bit());
        let experimental: [(&str, &[Control]); 3] = [
            ("SPRINT", &[Control::LeftStickPress]),
            ("JUMP", &[Control::A]),
            ("DUCK", &[Control::B]),
        ];
        assert_eq!(foot(&experimental), Layout::Experimental.bit());
        let left: [(&str, &[Control]); 2] = [
            ("SPRINT", &[Control::RightStickPress]),
            ("AIM", &[Control::RightTrigger]),
        ];
        assert_eq!(foot(&left), Layout::LeftHanded.bit());
        let all = Layout::Standard.bit() | Layout::Experimental.bit() | Layout::LeftHanded.bit();
        assert_eq!(foot(&[("ENTER_INTERACT", &[Control::Y])]), all);
        assert_eq!(foot(&[("SPRINT", &[])]), all);
        assert_eq!(foot(&[("SPRINT", &[Control::Right])]), 0);
        assert_eq!(
            foot(&[("SPRINT", &[Control::Right, Control::A])]),
            Layout::Standard.bit()
        );
        let wheel = |headlights: Control| {
            fitting(
                Situation::Vehicle,
                &[
                    ("VEHICLE_HANDBRAKE", buttons(&[Control::A])),
                    ("VEHICLE_HEADLIGHTS", buttons(&[headlights])),
                ],
            )
        };
        assert_eq!(wheel(Control::X), Layout::Standard.bit());
        assert_eq!(
            wheel(Control::B),
            Layout::Experimental.bit() | Layout::LeftHanded.bit()
        );
    }

    /// One button set names its control; none or two name nothing.
    #[test]
    fn a_single_button_names_its_control() {
        use super::single_button;
        assert_eq!(single_button(1 << 11), Some(Control::RightShoulder));
        assert_eq!(single_button(1), Some(Control::Up));
        assert_eq!(single_button(0), None);
        assert_eq!(single_button((1 << 11) | (1 << 5)), None);
    }

    /// Every input that tells the layouts apart names an action some
    /// layout places in its situation.
    #[test]
    fn the_telling_inputs_name_placed_actions() {
        use super::TELLING;
        for (_, situation, action) in TELLING {
            let placed = Layout::ALL.iter().any(|layout| {
                cells(*layout, situation)
                    .iter()
                    .any(|cell| cell.tap == Some(action) || cell.hold == Some(action))
            });
            assert!(placed, "{action}");
        }
    }

    /// At the wheel of a boat its own accelerate, brake and attack tell the
    /// layouts in place of a car's accelerate, brake and handbrake, the
    /// rest kept; on foot and at a car's wheel the inputs are as listed.
    #[test]
    fn a_boat_tells_the_layout_by_its_own_inputs() {
        use super::{BOAT_TELLING, TELLING, fitting, telling};
        let boat = telling(Situation::Vehicle, true);
        let car = telling(Situation::Vehicle, false);
        assert_eq!(car.len(), 7);
        assert_eq!(boat.len(), 7);
        for (hash, action) in BOAT_TELLING {
            assert!(boat.contains(&(hash, action)));
        }
        assert!(
            boat.iter()
                .all(|(_, action)| *action != "VEHICLE_HANDBRAKE")
        );
        assert!(
            car.iter()
                .all(|(hash, _)| TELLING.iter().any(|known| known.0 == *hash))
        );
        assert_eq!(
            telling(Situation::OnFoot, true),
            telling(Situation::OnFoot, false)
        );
        let bit = |control: Control| {
            1_u16
                << super::BUTTON_SOURCES
                    .iter()
                    .position(|known| *known == control)
                    .unwrap()
        };
        let seen = [
            ("VEHICLE_ACCELERATE", bit(Control::LeftTrigger)),
            ("VEHICLE_BRAKE", bit(Control::RightTrigger)),
            ("ATTACK", bit(Control::LeftShoulder)),
        ];
        assert_eq!(fitting(Situation::Vehicle, &seen), Layout::LeftHanded.bit());
    }

    /// No layout gives aiming from a vehicle a place of its own: the left
    /// shoulder holsters, opens the weapon wheel or attacks and the
    /// triggers brake and accelerate, so the vehicle's aim key reaches the
    /// game through its keyboard device rather than a button of the pad.
    #[test]
    fn no_vehicle_layout_aims_on_a_place_of_its_own() {
        for layout in Layout::ALL {
            let aims = cells(layout, Situation::Vehicle).iter().any(|cell| {
                [cell.tap, cell.hold]
                    .into_iter()
                    .flatten()
                    .any(|name| name.contains("AIM"))
            });
            assert!(!aims, "{layout:?}");
        }
    }

    /// The camera turns with the right stick and aiming pulls the left
    /// trigger in the standard and experimental layouts, on foot and while
    /// aiming; the left-handed layout swaps both, the left stick looking
    /// and the right trigger aiming.
    #[test]
    fn the_look_stick_and_the_aim_trigger_follow_the_layout() {
        for situation in [Situation::OnFoot, Situation::OnFootAim] {
            for layout in [Layout::Standard, Layout::Experimental] {
                assert_eq!(look_stick(layout, situation), Stick::Right);
                assert_eq!(aim_trigger(layout, situation), Control::LeftTrigger);
            }
            assert_eq!(look_stick(Layout::LeftHanded, situation), Stick::Left);
        }
        assert_eq!(
            aim_trigger(Layout::LeftHanded, Situation::OnFoot),
            Control::RightTrigger
        );
    }
}
