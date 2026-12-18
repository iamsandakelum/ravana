//! The keys Ravana starts with: the series' PC keys, placed on the game's
//! own actions. A layer lists only what it does not inherit; the first key
//! of an action is the one its prompts show.

use crate::layer::Layer;

/// The default keys of `layer`: its actions and their keys, by name.
#[must_use]
pub fn of(layer: Layer) -> &'static [(&'static str, &'static [&'static str])] {
    match layer {
        Layer::OnFoot => ON_FOOT,
        Layer::Aiming if shoulder_key() => AIMING,
        Layer::Aiming => AIMING_ARROW_SHOULDER,
        Layer::Driving => DRIVING,
        Layer::Bicycle => BICYCLE,
        Layer::Aircraft => AIRCRAFT,
        Layer::Melee => MELEE,
        Layer::Swimming => SWIMMING,
        Layer::Parachute => PARACHUTE,
        Layer::Unknown => UNKNOWN,
        Layer::Wheel if wheel_panels() => WHEEL,
        Layer::Wheel => WHEEL_ITEMS,
        Layer::Phone => PHONE,
        Layer::Dialog if esc_back() => DIALOG_ESC,
        Layer::Dialog => DIALOG,
        Layer::Menu if crate::hover::wanted() => MENU,
        Layer::Menu => MENU_KEYS_TABS,
        Layer::Map => MAP,
        _ => &[],
    }
}

/// On foot; aiming, in a passenger seat, swimming, under a parachute and
/// in a fist fight inherit it, and the vehicles what they share with it.
/// I, K, J and L push the stick the camera looks with, for puzzles and
/// prompts the mouse does not reach. U and O pull the left and right
/// triggers halfway, for the game's trigger puzzles and a gentle throttle;
/// while one is held, 7 and 8 ease the left trigger off and on, 9 and 0
/// the right. While Mouse4 or Right Alt is held the mouse points the right
/// stick. The wheel switches weapons, through the game's keyboard device.
const ON_FOOT: &[(&str, &[&str])] = &[
    ("move_forward", &["W"]),
    ("move_back", &["S"]),
    ("move_left", &["A"]),
    ("move_right", &["D"]),
    ("sprint", &["LShift", "Enter"]),
    ("jump", &["Space"]),
    ("duck", &["LCtrl"]),
    ("rest", &["X"]),
    ("enter_interact", &["F", "E"]),
    ("cover", &["Q"]),
    ("melee", &["R"]),
    ("holster", &["Tab"]),
    ("loadout", &["Tab"]),
    ("attack", &["Mouse1"]),
    ("aim", &["Mouse2"]),
    ("look_behind", &["C"]),
    ("view", &["V"]),
    ("map", &["M"]),
    ("pause", &["Esc", "P"]),
    ("detonate", &["G", "Right"]),
    ("switch_character", &["LAlt", "Right"]),
    ("hud", &["Z", "Down"]),
    ("hud_navigate", &["Down"]),
    ("phone", &["Mouse3", "Up"]),
    ("phone_scanner", &["Up"]),
    ("radio_toggle", &["Left"]),
    ("radio_menu", &["Left"]),
    ("look_up", &["I"]),
    ("look_down", &["K"]),
    ("look_left", &["J"]),
    ("look_right", &["L"]),
    ("special", &["CapsLock"]),
    ("walk", &["B"]),
    ("pointer", &["Mouse4", "RAlt"]),
    ("squeeze_lt", &["U"]),
    ("squeeze_rt", &["O"]),
    ("squeeze_lt_less", &["7"]),
    ("squeeze_lt_more", &["8"]),
    ("squeeze_rt_less", &["9"]),
    ("squeeze_rt_more", &["0"]),
    ("next_weapon", &["WheelDown"]),
    ("previous_weapon", &["WheelUp"]),
];

/// Aiming, as the game says: G throws, the wheel zooms the scope, X or
/// the left arrow switches the shoulder the camera looks over, and in the
/// layouts that leave A free while aiming, Left Shift or E talks to the
/// person held in the aim.
const AIMING: &[(&str, &[&str])] = &[
    ("talk", &["LShift", "E"]),
    ("quick_throw", &["G"]),
    ("detonate", &["Right"]),
    ("zoom_in", &["WheelUp", "Up"]),
    ("zoom_out", &["WheelDown", "Down"]),
    ("switch_shoulder", &["X", "Left"]),
];

/// Aiming with `RAVANA_SHOULDER_KEY=0`: as [`AIMING`], the shoulder
/// switched with the left arrow alone.
const AIMING_ARROW_SHOULDER: &[(&str, &[&str])] = &[
    ("talk", &["LShift", "E"]),
    ("quick_throw", &["G"]),
    ("detonate", &["Right"]),
    ("zoom_in", &["WheelUp", "Up"]),
    ("zoom_out", &["WheelDown", "Down"]),
];

/// Whether Esc goes back where the game's own keys have it cancel a screen
/// rather than pause, the game's pop-up screens and further pauses,
/// `RAVANA_ESC_BACK`, on unless 0. In play Esc always pauses.
pub(crate) fn esc_back() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_ESC_BACK").is_none_or(|value| value != "0"))
}

/// Whether X switches the shoulder while aiming, `RAVANA_SHOULDER_KEY`, on
/// unless 0: the key that rests on foot, free while aiming.
fn shoulder_key() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_SHOULDER_KEY").is_none_or(|value| value != "0"))
}

/// Driving a car, boat or motorbike; the right button aims from it,
/// through the game's keyboard device, without the brake or the weapon
/// wheel.
const DRIVING: &[(&str, &[&str])] = &[
    ("accelerate", &["W"]),
    ("brake", &["S"]),
    ("steer_left", &["A"]),
    ("steer_right", &["D"]),
    ("lean_forward", &["LShift"]),
    ("lean_back", &["LCtrl"]),
    ("handbrake", &["Space"]),
    ("exit", &["F"]),
    ("horn", &["N", "E"]),
    ("headlights", &["H", "X"]),
    ("vehicle_duck", &["X"]),
    ("vehicle_menu", &["Q", "Left"]),
    ("indicate_left", &["Left"]),
    ("indicate_right", &["Right"]),
    ("ilo", &["Up"]),
    ("hud_navigate", &["Down"]),
    ("free_look", &["Mouse4", "RAlt"]),
    ("vehicle_aim", &["Mouse2"]),
];

/// Riding a bicycle; what it shares with driving is inherited.
const BICYCLE: &[(&str, &[&str])] = &[
    ("pedal", &["W"]),
    ("pedal_fast", &["CapsLock"]),
    ("brake_rear", &["S"]),
    ("brake", &["S"]),
    ("brake_front", &["Q"]),
    ("bunnyhop", &["Space"]),
    ("dismount", &["F"]),
    ("bell", &["E"]),
];

/// Flying: W and S throttle, Shift and Ctrl pitch, A and D roll, Q and E
/// yaw and G works the landing gear; what it shares with driving is
/// inherited, but Q yaws rather than holding the vehicle menu, and I, K,
/// J and L pitch and roll here, so the camera's look keys are none.
const AIRCRAFT: &[(&str, &[&str])] = &[
    ("throttle_up", &["W"]),
    ("throttle_down", &["S"]),
    ("yaw_left", &["Q"]),
    ("yaw_right", &["E"]),
    ("pitch_forward", &["LShift", "Num8", "I"]),
    ("pitch_back", &["LCtrl", "Num5", "K"]),
    ("roll_left", &["A", "Num4", "J"]),
    ("roll_right", &["D", "Num6", "L"]),
    ("attack", &["Mouse1", "Space"]),
    ("landing_gear", &["G"]),
    ("radio_toggle", &["Left"]),
    ("vehicle_menu", &["Left"]),
    ("look_up", &[]),
    ("look_down", &[]),
    ("look_left", &[]),
    ("look_right", &[]),
];

/// A fist fight the game holds: the left button and R attack, F grapples;
/// Space dodges and the right button locks on, as they jump and aim on
/// foot.
const MELEE: &[(&str, &[&str])] = &[("melee", &["Mouse1", "R"]), ("grapple", &["F"])];

/// Swimming, while the game reads its dive: Ctrl and Q dive; Space
/// surfaces and Shift swims fast, as their buttons on foot are the swim's;
/// the rest as on foot.
const SWIMMING: &[(&str, &[&str])] = &[("dive", &["LCtrl", "Q"])];

/// Under a parachute: Space and Left Shift open it, whichever of the two
/// the layout's open button takes from foot; the rest as on foot.
const PARACHUTE: &[(&str, &[&str])] = &[("open", &["Space", "LShift"])];

/// A situation Ravana cannot read: the keys on foot, and Backspace to go
/// back in menus.
const UNKNOWN: &[(&str, &[&str])] = &[("back", &["Backspace"])];

/// Whether a wheel over `base` may be the vehicle's radio and vehicle
/// menu read the way its controls ask, `RAVANA_VEHICLE_MENU`, on unless 0:
/// in a car, boat or motorbike, at the wheel or beside it, the menu's tabs
/// take the right stick up and down and its stations the shoulder buttons,
/// so the mouse's flicks push the stick one step each and the mouse wheel
/// steps through the stations. It is that menu only while the D-pad's left
/// holds it open; the weapon and item wheel opened in a vehicle keeps the
/// mouse's pointer and its item steps.
pub(crate) fn seated_menu(base: Layer) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    matches!(base, Layer::Driving | Layer::Passenger)
        && *ON.get_or_init(|| {
            std::env::var_os("RAVANA_VEHICLE_MENU").is_none_or(|value| value != "0")
        })
}

/// Whether the mouse wheel tilted, or turned with Shift held, turns the
/// weapon and radio wheels' panels, `RAVANA_WHEEL_PANELS`, on unless 0.
pub(crate) fn wheel_panels() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_WHEEL_PANELS").is_none_or(|value| value != "0"))
}

/// The weapon and radio wheels: the mouse wheel steps through items, the
/// middle button, E or the wheel tilted right turns to the next panel and
/// Q or the wheel tilted left to the one before, in every seat, the wheel
/// turned with Shift held counting as tilted, the up and down arrows push
/// the right stick, as the vehicle menu's tabs take it, and the other
/// mouse buttons do nothing.
const WHEEL: &[(&str, &[&str])] = &[
    ("next_item", &["WheelDown"]),
    ("previous_item", &["WheelUp"]),
    ("next_panel", &["Mouse3", "E", "WheelRight"]),
    ("previous_panel", &["Q", "WheelLeft"]),
    ("list_up", &["Up"]),
    ("list_down", &["Down"]),
    ("ignore", &["Mouse1", "Mouse2"]),
];

/// The wheels with `RAVANA_WHEEL_PANELS=0`: as [`WHEEL`], the panels turned
/// with the middle button, E and Q alone.
const WHEEL_ITEMS: &[(&str, &[&str])] = &[
    ("next_item", &["WheelDown"]),
    ("previous_item", &["WheelUp"]),
    ("next_panel", &["Mouse3", "E"]),
    ("previous_panel", &["Q"]),
    ("list_up", &["Up"]),
    ("list_down", &["Down"]),
    ("ignore", &["Mouse1", "Mouse2"]),
];

/// The phone, over the keys of the situation beneath: Backspace goes
/// back, Delete takes its extra option, and the arrows and the wheel move
/// through its lists. It takes no key the situation beneath presses
/// another button with, so a key a prompt shows there presses the same
/// button with the phone up, in its camera too: the key that presses A
/// beneath selects, and the mouse buttons fire and aim as beneath.
const PHONE: &[(&str, &[&str])] = &[
    ("select", &[]),
    ("back", &["Backspace"]),
    ("option", &[]),
    ("extra", &["Delete"]),
    ("up", &["Up", "WheelUp"]),
    ("down", &["Down", "WheelDown"]),
    ("left", &["Left"]),
    ("right", &["Right"]),
];

/// A dialog or one of the game's further pauses, over the keys of the
/// situation beneath: Enter and the left button accept, Backspace and the
/// right button go back, and Esc, which the game's own keys have cancel
/// there.
const DIALOG_ESC: &[(&str, &[&str])] = &[
    ("accept", &["Enter", "Mouse1"]),
    ("back", &["Backspace", "Mouse2", "Esc"]),
];

/// A dialog or a further pause with `RAVANA_ESC_BACK=0`: as
/// [`DIALOG_ESC`], Esc pausing as beneath.
const DIALOG: &[(&str, &[&str])] = &[
    ("accept", &["Enter", "Mouse1"]),
    ("back", &["Backspace", "Mouse2"]),
];

/// Menus and the front end. I, K, J and L hold the right stick, which
/// scrolls and turns previews, where the wheel only nudges it; the side
/// buttons switch tabs, as the pointer works the menus.
const MENU: &[(&str, &[&str])] = &[
    ("accept", &["Enter", "Mouse1"]),
    ("back", &["Esc", "Backspace", "Mouse2"]),
    ("option", &["Space"]),
    ("extra", &["Tab"]),
    ("tab_left", &["Q", "Mouse4"]),
    ("tab_right", &["E", "Mouse5"]),
    ("page_left", &["PageDown"]),
    ("page_right", &["PageUp"]),
    ("press_left_stick", &["LShift"]),
    ("press_right_stick", &["LCtrl"]),
    ("pause", &["P"]),
    ("select", &["CapsLock"]),
    ("up", &["Up"]),
    ("down", &["Down"]),
    ("left", &["Left"]),
    ("right", &["Right"]),
    ("move_forward", &["W"]),
    ("move_back", &["S"]),
    ("move_left", &["A"]),
    ("move_right", &["D"]),
    ("scroll_up", &["WheelUp", "I"]),
    ("scroll_down", &["WheelDown", "K"]),
    ("scroll_left", &["WheelLeft", "J"]),
    ("scroll_right", &["WheelRight", "L"]),
];

/// Menus with `RAVANA_MENU_HOVER=0`: as [`MENU`], tabs switched with Q and
/// E alone.
const MENU_KEYS_TABS: &[(&str, &[&str])] = &[
    ("accept", &["Enter", "Mouse1"]),
    ("back", &["Esc", "Backspace", "Mouse2"]),
    ("option", &["Space"]),
    ("extra", &["Tab"]),
    ("tab_left", &["Q"]),
    ("tab_right", &["E"]),
    ("page_left", &["PageDown"]),
    ("page_right", &["PageUp"]),
    ("press_left_stick", &["LShift"]),
    ("press_right_stick", &["LCtrl"]),
    ("pause", &["P"]),
    ("select", &["CapsLock"]),
    ("up", &["Up"]),
    ("down", &["Down"]),
    ("left", &["Left"]),
    ("right", &["Right"]),
    ("move_forward", &["W"]),
    ("move_back", &["S"]),
    ("move_left", &["A"]),
    ("move_right", &["D"]),
    ("scroll_up", &["WheelUp", "I"]),
    ("scroll_down", &["WheelDown", "K"]),
    ("scroll_left", &["WheelLeft", "J"]),
    ("scroll_right", &["WheelRight", "L"]),
];

/// The full map: as menus, with the wheel on the triggers, the middle
/// button for the extra option, the side buttons on the shoulders, M to
/// close it, and Home and End where the wheel was, beside I and K. With
/// the mouse on the map the wheel zooms around the pointer instead, and
/// the left and middle buttons press only when clicked, as a drag pans.
const MAP: &[(&str, &[&str])] = &[
    ("back", &["Esc", "Backspace", "Mouse2", "M"]),
    ("extra", &["Tab", "Mouse3"]),
    ("tab_left", &["Q", "Mouse4"]),
    ("tab_right", &["E", "Mouse5"]),
    ("page_left", &["PageDown", "WheelDown"]),
    ("page_right", &["PageUp", "WheelUp"]),
    ("scroll_up", &["Home", "I"]),
    ("scroll_down", &["End", "K"]),
];
