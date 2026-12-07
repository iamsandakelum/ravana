//! Tests of the keys prompts show for the game's own inputs: each action
//! of the README's tables, in its situation, shows the README's key, and
//! a prompt the game draws on another button than its action's shows the
//! button's key instead.

use super::{INPUTS, Input, choices, choices_in, drawn, keycap, named, position};
use crate::action::{Control, Kind};
use crate::bindings::Table;
use crate::icon;
use crate::key::Key;
use crate::layer::{Layer, Stack};
use crate::layout::{Family, Layout};
use crate::settings::{Controls, parse};

/// The key named `name`.
fn key(name: &str) -> Key {
    Key::named(name).unwrap()
}

/// The table `text`'s `[controls]` builds under the standard layout, on
/// foot and in vehicles, which these tests read buttons against.
fn built(text: &str) -> Table {
    let (mut controls, problems) = parse(text);
    assert_eq!(problems, Vec::new());
    controls.settings.layout = Layout::Standard;
    controls.settings.vehicle_layout = Layout::Standard;
    Table::build(&controls).unwrap()
}

/// The input named `name`, which prompts know.
fn known(name: &str) -> &'static Input {
    named(ravana_title::sites::name_hash(name)).unwrap_or_else(|| panic!("{name} is not known"))
}

/// The key's name a prompt for the input `name` shows, drawn on
/// `control`, while the keys follow `base`.
fn shown(table: &Table, name: &str, control: Control, base: Layer) -> Option<&'static str> {
    keycap(table, known(name), control, base).map(|(_, key)| key.name())
}

/// Checks each `(input, button, README key)` row while the keys follow
/// `base`.
fn check(table: &Table, base: Layer, rows: &[(&str, Control, &str)]) {
    for (name, control, expected) in rows {
        assert_eq!(
            shown(table, name, *control, base),
            Some(key(expected).name()),
            "{base:?} {name} on {control:?}"
        );
    }
}

/// On foot, every action of the README's table that the game names an
/// input for shows the README's key.
#[test]
fn on_foot_prompts() {
    let table = built("");
    check(
        &table,
        Layer::OnFoot,
        &[
            ("INPUT_ENTER", Control::Y, "F"),
            ("INPUT_CONTEXT_Y", Control::Y, "F"),
            ("INPUT_SPRINT", Control::A, "LShift"),
            ("INPUT_JUMP", Control::X, "Space"),
            ("INPUT_DUCK", Control::LeftStickPress, "LCtrl"),
            ("INPUT_COVER", Control::RightShoulder, "Q"),
            ("INPUT_MELEE_ATTACK", Control::B, "R"),
            ("INPUT_ATTACK", Control::RightTrigger, "Mouse1"),
            ("INPUT_AIM", Control::LeftTrigger, "Mouse2"),
            ("INPUT_TOGGLE_HOLSTER", Control::LeftShoulder, "Tab"),
            ("INPUT_SELECT_ITEM_WHEEL", Control::LeftShoulder, "Tab"),
            ("INPUT_LOOK_BEHIND", Control::RightStickPress, "C"),
            ("INPUT_NEXT_CAMERA", Control::View, "V"),
            ("INPUT_PHONE", Control::Up, "Mouse3"),
            ("INPUT_HUD_SPECIAL", Control::Down, "Z"),
            ("INPUT_DETONATE", Control::Right, "G"),
            ("INPUT_SWITCH_CHARACTER", Control::Right, "LAlt"),
            ("INPUT_CHARACTER_WHEEL", Control::Right, "LAlt"),
            ("INPUT_MAP", Control::Menu, "M"),
        ],
    );
    let on_foot = Stack::Base(Layer::OnFoot, None);
    let button = |control, kind| table.keycap(on_foot, control, Some(kind)).map(Key::name);
    assert_eq!(button(Control::LeftStickPress, Kind::Hold), Some("X"));
    assert_eq!(button(Control::Menu, Kind::Tap), Some("Esc"));
    assert_eq!(button(Control::Y, Kind::Tap), Some("F"));
}

/// At the wheel of a car, boat or motorbike, every action of the README's
/// table shows the README's key, the headlights and ducking apart though
/// both are the same button.
#[test]
fn driving_prompts() {
    let table = built("");
    check(
        &table,
        Layer::Driving,
        &[
            ("INPUT_VEH_ACCELERATE", Control::RightTrigger, "W"),
            ("INPUT_VEH_CAR_ACCELERATE", Control::RightTrigger, "W"),
            ("INPUT_VEH_BRAKE", Control::LeftTrigger, "S"),
            ("INPUT_VEH_MOVE_LEFT_ONLY", Control::LeftStickLeft, "A"),
            ("INPUT_VEH_MOVE_RIGHT_ONLY", Control::LeftStickRight, "D"),
            ("INPUT_VEH_MOVE_UP_ONLY", Control::LeftStickUp, "LShift"),
            ("INPUT_VEH_MOVE_DOWN_ONLY", Control::LeftStickDown, "LCtrl"),
            ("INPUT_VEH_HANDBRAKE", Control::A, "Space"),
            ("INPUT_VEH_EXIT", Control::Y, "F"),
            ("INPUT_ENTER", Control::Y, "F"),
            ("INPUT_VEH_HORN", Control::LeftStickPress, "E"),
            ("INPUT_VEH_HEADLIGHT", Control::X, "H"),
            ("INPUT_VEH_DUCK", Control::X, "X"),
            ("INPUT_VEH_ATTACK", Control::RightShoulder, "Mouse1"),
            ("INPUT_VEH_INDICATOR_LEFT", Control::Left, "Left"),
            ("INPUT_VEH_INDICATOR_RIGHT", Control::Right, "Right"),
        ],
    );
    let driving = Stack::Base(Layer::Driving, None);
    let button = |control, kind| table.keycap(driving, control, Some(kind)).map(Key::name);
    assert_eq!(button(Control::Left, Kind::Hold), Some("Q"));
    assert_eq!(button(Control::A, Kind::Tap), Some("Space"));
    assert_eq!(button(Control::Y, Kind::Tap), Some("F"));
}

/// On a bicycle, every action of the README's table shows the README's
/// key, getting off among them.
#[test]
fn bicycle_prompts() {
    let table = built("");
    check(
        &table,
        Layer::Bicycle,
        &[
            ("INPUT_VEH_PUSHBIKE_PEDAL", Control::A, "W"),
            ("INPUT_VEH_PUSHBIKE_SPRINT", Control::A, "W"),
            ("INPUT_VEH_PUSHBIKE_REAR_BRAKE", Control::LeftTrigger, "S"),
            ("INPUT_VEH_PUSHBIKE_FRONT_BRAKE", Control::RightTrigger, "Q"),
            ("INPUT_VEH_PUSHBIKE_JUMP", Control::X, "Space"),
            ("INPUT_VEH_EXIT", Control::Y, "F"),
            ("INPUT_VEH_PUSHBIKE_BELL", Control::LeftStickPress, "E"),
        ],
    );
    let (layer, _) = keycap(&table, known("INPUT_VEH_EXIT"), Control::Y, Layer::Bicycle).unwrap();
    assert_eq!(layer, Layer::Bicycle);
}

/// At the controls of an aircraft, every action of the README's table
/// shows the README's key; the landing gear, which the game names no
/// known input for, shows its button's key.
#[test]
fn flying_prompts() {
    let table = built("");
    check(
        &table,
        Layer::Aircraft,
        &[
            ("INPUT_VEH_FLY_THROTTLE_UP", Control::RightTrigger, "W"),
            ("INPUT_VEH_PLANE_THROTTLE_UP", Control::RightTrigger, "W"),
            ("INPUT_VEH_FLY_THROTTLE_DOWN", Control::LeftTrigger, "S"),
            ("INPUT_VEH_FLY_YAW_LEFT", Control::X, "A"),
            ("INPUT_VEH_FLY_YAW_RIGHT", Control::B, "D"),
            ("INPUT_VEH_FLY_PITCH_UP_ONLY", Control::LeftStickUp, "Num8"),
            (
                "INPUT_VEH_FLY_PITCH_DOWN_ONLY",
                Control::LeftStickDown,
                "Num5",
            ),
            (
                "INPUT_VEH_FLY_ROLL_LEFT_ONLY",
                Control::LeftStickLeft,
                "Num4",
            ),
            (
                "INPUT_VEH_FLY_ROLL_RIGHT_ONLY",
                Control::LeftStickRight,
                "Num6",
            ),
            ("INPUT_VEH_FLY_ATTACK", Control::RightShoulder, "Mouse1"),
            ("INPUT_VEH_EXIT", Control::Y, "F"),
        ],
    );
    let aircraft = Stack::Base(Layer::Aircraft, None);
    let gear = table.keycap(aircraft, Control::LeftStickPress, Some(Kind::Tap));
    assert_eq!(gear.map(Key::name), Some("G"));
}

/// In menus the game's inputs are left to the buttons, whose keys are the
/// README's.
#[test]
fn menu_prompts() {
    let table = built("");
    for name in [
        "INPUT_FRONTEND_ACCEPT",
        "INPUT_FRONTEND_CANCEL",
        "INPUT_GAME_MENU_ACCEPT",
    ] {
        assert_eq!(named(ravana_title::sites::name_hash(name)), None, "{name}");
    }
    let menu = Stack::Exclusive(Layer::Menu);
    for (control, expected) in [
        (Control::A, "Enter"),
        (Control::B, "Esc"),
        (Control::X, "Space"),
        (Control::Y, "Tab"),
        (Control::LeftShoulder, "Q"),
        (Control::RightShoulder, "E"),
        (Control::LeftTrigger, "PageDown"),
        (Control::RightTrigger, "PageUp"),
        (Control::Up, "Up"),
        (Control::Down, "Down"),
        (Control::Left, "Left"),
        (Control::Right, "Right"),
    ] {
        assert_eq!(
            table.keycap(menu, control, Some(Kind::Tap)).map(Key::name),
            Some(key(expected).name()),
            "{control:?}"
        );
    }
}

/// A prompt for an input of the world shows its action's key even while
/// the keys follow a menu or the map: entering a car shows F, not the
/// menu's Tab or Enter. In a situation of the world, a prompt of an action
/// of another situation shows nothing here, so the key of its button
/// there is shown, one that presses it.
#[test]
fn prompts_follow_the_input() {
    let table = built("");
    for base in [Layer::Menu, Layer::Map, Layer::Overlay] {
        assert_eq!(shown(&table, "INPUT_ENTER", Control::Y, base), Some("F"));
        assert_eq!(
            shown(&table, "INPUT_VEH_HANDBRAKE", Control::A, base),
            Some("Space")
        );
    }
    assert_eq!(
        shown(&table, "INPUT_VEH_EXIT", Control::Y, Layer::OnFoot),
        None
    );
    assert_eq!(
        shown(&table, "INPUT_VEH_HANDBRAKE", Control::A, Layer::OnFoot),
        None
    );
    assert_eq!(
        shown(&table, "INPUT_JUMP", Control::X, Layer::Driving),
        None
    );
    let on_foot = Stack::Base(Layer::OnFoot, None);
    assert_eq!(
        table
            .keycap(on_foot, Control::A, Some(Kind::Tap))
            .map(Key::name),
        Some("LShift")
    );
}

/// A prompt the game draws on a button its action does not press shows
/// nothing here, so the button's key is shown.
#[test]
fn other_buttons_fall_back() {
    let table = built("");
    assert_eq!(shown(&table, "INPUT_JUMP", Control::A, Layer::OnFoot), None);
    assert_eq!(
        shown(
            &table,
            "INPUT_VEH_HANDBRAKE",
            Control::RightShoulder,
            Layer::Driving
        ),
        None
    );
}

/// `[controls]` changes what prompts show, situation by situation.
#[test]
fn prompts_follow_changes() {
    let table = built(
        "[controls.on_foot]\nenter_interact = [\"T\"]\n[controls.driving]\nhandbrake = [\"K\"]\n",
    );
    assert_eq!(
        shown(&table, "INPUT_ENTER", Control::Y, Layer::OnFoot),
        Some("T")
    );
    assert_eq!(
        shown(&table, "INPUT_VEH_EXIT", Control::Y, Layer::Driving),
        Some("F")
    );
    assert_eq!(
        shown(&table, "INPUT_ENTER", Control::Y, Layer::Driving),
        Some("F")
    );
    assert_eq!(
        shown(&table, "INPUT_VEH_HANDBRAKE", Control::A, Layer::Driving),
        Some("K")
    );
    let unbound = built("[controls.driving]\nhorn = []\n");
    assert_eq!(
        shown(
            &unbound,
            "INPUT_VEH_HORN",
            Control::LeftStickPress,
            Layer::Driving
        ),
        None
    );
}

/// A passenger seat and a situation Ravana cannot read look up on foot's
/// actions in themselves.
#[test]
fn seats_like_on_foot() {
    let table = built("");
    for base in [Layer::Passenger, Layer::Unknown] {
        let found = keycap(&table, known("INPUT_ENTER"), Control::Y, base).unwrap();
        assert_eq!(found, (base, key("F")));
    }
}

/// Pedalling fast is its own key under the experimental layout and pedalling
/// under the standard one.
#[test]
fn layouts_pick_the_action() {
    let mut controls = Controls::default();
    controls.settings.layout = Layout::Experimental;
    controls.settings.vehicle_layout = Layout::Experimental;
    let experimental = Table::build(&controls).unwrap();
    assert_eq!(
        shown(
            &experimental,
            "INPUT_VEH_PUSHBIKE_SPRINT",
            Control::A,
            Layer::Bicycle
        ),
        Some("CapsLock")
    );
    assert_eq!(
        shown(
            &experimental,
            "INPUT_VEH_PUSHBIKE_PEDAL",
            Control::RightTrigger,
            Layer::Bicycle
        ),
        Some("W")
    );
    assert_eq!(
        shown(&experimental, "INPUT_JUMP", Control::A, Layer::OnFoot),
        Some("Space")
    );
}

/// Every input prompts know has a name of its own and a hash of its own,
/// stands for at most as many actions as a prompt weighs, each action of a
/// situation's layout, and is found by its hash.
#[test]
fn inputs_are_sound() {
    for (index, input) in INPUTS.iter().enumerate() {
        assert!(input.name.starts_with("INPUT_"), "{}", input.name);
        assert_eq!(input.hash, ravana_title::sites::name_hash(input.name));
        assert!(!input.places.is_empty() && input.places.len() <= super::PLACES);
        assert_eq!(position(input.hash), Some(index));
        assert!(
            INPUTS[index + 1..]
                .iter()
                .all(|other| other.hash != input.hash),
            "{}",
            input.name
        );
        let found = Layout::ALL.iter().any(|layout| {
            let mut controls = Controls::default();
            controls.settings.layout = *layout;
            controls.settings.vehicle_layout = *layout;
            let table = Table::build(&controls).unwrap();
            !choices(&table, input, input.places[0].0).is_empty()
        });
        assert!(found, "{} stands for no action", input.name);
    }
    assert_eq!(
        named(0xCEFD_9220).map(|input| input.name),
        Some("INPUT_ENTER")
    );
    assert_eq!(named(0), None);
}

/// The button the game draws an input on tells its layout: sprint on A is
/// the standard layout's, on the left stick the game's own, on the right
/// stick the left-handed one's; jump on A fits the game's own and the
/// left-handed one; duck on the left stick is the standard layout's, and
/// in vehicles the headlights on X too. Getting in on Y fits every layout,
/// an input of both halves tells nothing, and a button no layout gives the
/// input fits none.
#[test]
fn prompts_tell_the_layout() {
    let hash = ravana_title::sites::name_hash;
    let bits = |layouts: &[Layout]| layouts.iter().fold(0, |bits, layout| bits | layout.bit());
    let on_foot = |layouts: &[Layout]| Some((Family::OnFoot, bits(layouts)));
    let vehicle = |layouts: &[Layout]| Some((Family::Vehicle, bits(layouts)));
    assert_eq!(
        drawn(hash("INPUT_SPRINT"), Control::A),
        on_foot(&[Layout::Standard])
    );
    assert_eq!(
        drawn(hash("INPUT_SPRINT"), Control::LeftStickPress),
        on_foot(&[Layout::Experimental])
    );
    assert_eq!(
        drawn(hash("INPUT_SPRINT"), Control::RightStickPress),
        on_foot(&[Layout::LeftHanded])
    );
    assert_eq!(
        drawn(hash("INPUT_JUMP"), Control::A),
        on_foot(&[Layout::Experimental, Layout::LeftHanded])
    );
    assert_eq!(
        drawn(hash("INPUT_DUCK"), Control::LeftStickPress),
        on_foot(&[Layout::Standard])
    );
    assert_eq!(
        drawn(hash("INPUT_VEH_HEADLIGHT"), Control::X),
        vehicle(&[Layout::Standard])
    );
    assert_eq!(
        drawn(hash("INPUT_VEH_HEADLIGHT"), Control::B),
        vehicle(&[Layout::Experimental, Layout::LeftHanded])
    );
    assert_eq!(
        drawn(hash("INPUT_CONTEXT_Y"), Control::Y),
        on_foot(&Layout::ALL)
    );
    assert_eq!(drawn(hash("INPUT_ENTER"), Control::Y), None);
    assert_eq!(drawn(hash("INPUT_SPRINT"), Control::Menu), on_foot(&[]));
    assert_eq!(drawn(0, Control::A), None);
}

/// In every layout and every situation of the world, with or without the
/// wheel or the phone over it, the key each prompt of a game input names
/// presses the button the game draws the input on, as the input's action
/// presses it, there: no prompt names a key that does nothing where it is
/// drawn, on foot, at the wheel of a car or a boat, on a bicycle, at the
/// controls of an aircraft, swimming, under a parachute or fighting. In
/// every situation, menus and the map among them, the key a prompt of a
/// button alone names, as for an input prompts do not know, taps that
/// button there.
#[test]
fn every_prompt_key_does_its_action() {
    let mut wrong = Vec::new();
    for layout in Layout::ALL {
        let mut controls = Controls::default();
        controls.settings.layout = layout;
        controls.settings.vehicle_layout = layout;
        let table = Table::build(&controls).unwrap();
        for stack in Stack::all() {
            for number in icon::ICONS {
                let (Some(keys), Some(drawn)) = (
                    icon::keys(&table, stack, number, Some(Kind::Tap)),
                    icon::controls(number),
                ) else {
                    continue;
                };
                for (key, control) in keys.iter().zip(drawn) {
                    let reached = table
                        .slot(stack, *key)
                        .and_then(|slot| slot.output.covers(Kind::Tap));
                    if *key != Key::MOTION && reached != Some(*control) {
                        wrong.push(format!(
                            "{layout:?} {stack:?}: icon {number} shows {} for {control:?}, which reaches {reached:?}",
                            key.name()
                        ));
                    }
                }
            }
            if !matches!(stack, Stack::Base(..)) {
                continue;
            }
            for input in INPUTS {
                for (layer, control, kind, key) in choices_in(&table, input, stack) {
                    let reached = table
                        .slot(stack, key)
                        .and_then(|slot| slot.output.covers(kind));
                    if reached != Some(control) {
                        wrong.push(format!(
                            "{layout:?} {stack:?}: {} shows {} for {layer:?} {control:?} {kind:?}, which reaches {reached:?}",
                            input.name,
                            key.name()
                        ));
                    }
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}
