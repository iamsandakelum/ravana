//! Tests of the table: the defaults, inheritance, outputs, prompts and
//! the promises every table keeps.

use std::fmt::Write as _;

use super::{Output, Table, current, publish};
use crate::action::{self, ALL_CONTROLS, Control, Kind, Stick, Target};
use crate::defaults;
use crate::key::Key;
use crate::layer::{BASES, Layer, Stack, ViewButton};
use crate::layout::{self, Layout, Place, Situation};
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

/// The mistakes `text`'s `[controls]` makes, as described.
fn refused(text: &str) -> Vec<String> {
    let (controls, mut problems) = parse(text);
    if problems.is_empty() {
        problems = Table::build(&controls).err().unwrap_or_default();
    }
    problems
        .iter()
        .map(|problem| problem.describe(text))
        .collect()
}

/// Every table checked keeps I1: each key a prompt shows reaches the
/// control with an output that covers the kind asked.
fn assert_sound(table: &Table) {
    for stack in Stack::all() {
        for control in ALL_CONTROLS {
            for kind in [Kind::Tap, Kind::Hold] {
                for shown in table.keycaps(stack, control, kind).iter() {
                    if shown == Key::MOTION {
                        continue;
                    }
                    let slot = table.slot(stack, shown).unwrap();
                    assert_eq!(
                        slot.output.covers(kind),
                        Some(control),
                        "{stack:?} {control:?} {kind:?} shows {}",
                        shown.name()
                    );
                }
            }
        }
    }
}

/// The defaults build under every layout and View setting and keep I1;
/// under every layout they keep I2: every press the game's layout gives a
/// meaning in each base layer has a key, each stick every way, and in
/// menus every control has one.
#[test]
fn defaults_are_sound_and_complete() {
    for layout in Layout::ALL {
        for view in [ViewButton::Camera, ViewButton::Map] {
            let mut controls = Controls::default();
            controls.settings.layout = layout;
            controls.settings.vehicle_layout = layout;
            controls.settings.view_button = view;
            let table = Table::build(&controls).unwrap();
            assert_sound(&table);
            for control in ALL_CONTROLS {
                for kind in [Kind::Tap, Kind::Hold] {
                    for menu in [Layer::Menu, Layer::Map] {
                        let shown = table.keycaps(Stack::Exclusive(menu), control, kind).first();
                        assert!(shown.is_some(), "{menu:?} {control:?} {kind:?} has no key");
                    }
                }
            }
        }
    }
    for layout in Layout::ALL {
        complete_under(layout);
    }
}

/// Under `layout` every press the game's layout gives a meaning in each
/// base layer has a key, and each stick every way.
fn complete_under(layout: Layout) {
    let table = laid_out(layout);
    for base in BASES {
        let Some(situation) = base.situation() else {
            continue;
        };
        let stack = Stack::Base(base, None);
        for cell in layout::cells(layout, situation) {
            let needs: Vec<(Control, Kind)> = if let Some(control) = cell.place.control() {
                [(cell.tap, Kind::Tap), (cell.hold, Kind::Hold)]
                    .into_iter()
                    .filter(|(meaning, _)| meaning.and_then(action::named).is_some())
                    .map(|(_, kind)| (control, kind))
                    .collect()
            } else {
                let side = if cell.place == Place::LeftStick {
                    Stick::Left
                } else {
                    Stick::Right
                };
                Control::directions(side)
                    .into_iter()
                    .map(|control| (control, Kind::Tap))
                    .collect()
            };
            for (control, kind) in needs {
                assert!(
                    table.keycaps(stack, control, kind).first().is_some(),
                    "{layout:?} {base:?} {control:?} {kind:?} has no key"
                );
            }
        }
    }
}

/// The series' PC keys on foot: the button itself where the key has all
/// its meanings or the tap's, so a key held holds the button as the pad
/// does, a hold where it has the hold's alone and the button means
/// something else tapped. With `RAVANA_TAP_KEYS_HOLD=0` a key with the
/// tap's meaning alone taps where the button means something else held.
#[test]
fn on_foot_outputs() {
    let table = built("");
    let on_foot = |name| table.output(Layer::OnFoot, key(name));
    assert_eq!(on_foot("Q"), Some(Output::Button(Control::RightShoulder)));
    assert_eq!(
        on_foot("LCtrl"),
        Some(Output::Button(Control::LeftStickPress))
    );
    assert_eq!(
        on_foot("X"),
        Some(Output::HoldOnly(Control::LeftStickPress))
    );
    assert_eq!(on_foot("Tab"), Some(Output::Button(Control::LeftShoulder)));
    assert_eq!(on_foot("LAlt"), Some(Output::HoldOnly(Control::Right)));
    assert_eq!(on_foot("G"), Some(Output::Button(Control::Right)));
    assert_eq!(on_foot("Right"), Some(Output::Button(Control::Right)));
    assert_eq!(
        on_foot("Mouse2"),
        Some(Output::Button(Control::LeftTrigger))
    );
    assert_eq!(
        on_foot("Mouse1"),
        Some(Output::Button(Control::RightTrigger))
    );
    assert_eq!(on_foot("C"), Some(Output::Button(Control::RightStickPress)));
    assert_eq!(on_foot("W"), Some(Output::Axis(Control::LeftStickUp)));
    assert_eq!(on_foot("Mouse3"), Some(Output::Button(Control::Up)));
    assert_eq!(on_foot("M"), Some(Output::Button(Control::Menu)));
    assert_eq!(on_foot("Esc"), Some(Output::Button(Control::Menu)));
    assert_eq!(on_foot("H"), None);
    super::TAPS_TESTED.set(true);
    let tapped = built("");
    super::TAPS_TESTED.set(false);
    let tapping = |name| tapped.output(Layer::OnFoot, key(name));
    assert_eq!(tapping("Q"), Some(Output::Tap(Control::RightShoulder)));
    assert_eq!(tapping("LCtrl"), Some(Output::Tap(Control::LeftStickPress)));
    assert_eq!(tapping("G"), Some(Output::Tap(Control::Right)));
    assert_eq!(tapping("Mouse3"), Some(Output::Tap(Control::Up)));
    assert_eq!(
        tapped.output(Layer::Aiming, key("Q")),
        Some(Output::Tap(Control::RightShoulder))
    );
    assert_eq!(
        tapped.output(Layer::Driving, key("H")),
        Some(Output::Tap(Control::X))
    );
}

/// Driving, flying, a bicycle and a passenger seat, as the defaults say.
#[test]
fn vehicle_outputs() {
    let table = built("");
    let driving = |name| table.output(Layer::Driving, key(name));
    assert_eq!(driving("W"), Some(Output::Button(Control::RightTrigger)));
    assert_eq!(driving("Space"), Some(Output::Button(Control::A)));
    assert_eq!(driving("H"), Some(Output::Button(Control::X)));
    assert_eq!(driving("X"), Some(Output::Button(Control::X)));
    assert_eq!(driving("Q"), Some(Output::HoldOnly(Control::Left)));
    assert_eq!(
        driving("Mouse1"),
        Some(Output::Button(Control::RightShoulder))
    );
    assert_eq!(
        driving("Mouse2"),
        Some(Output::Native(crate::native::Native::VehicleAim))
    );
    assert_eq!(driving("LShift"), Some(Output::Axis(Control::LeftStickUp)));
    assert_eq!(driving("Tab"), Some(Output::Button(Control::LeftShoulder)));
    let aircraft = |name| table.output(Layer::Aircraft, key(name));
    assert_eq!(aircraft("Q"), Some(Output::Button(Control::X)));
    assert_eq!(aircraft("E"), Some(Output::Button(Control::B)));
    assert_eq!(aircraft("A"), Some(Output::Axis(Control::LeftStickLeft)));
    assert_eq!(aircraft("D"), Some(Output::Axis(Control::LeftStickRight)));
    assert_eq!(aircraft("LShift"), Some(Output::Axis(Control::LeftStickUp)));
    assert_eq!(
        aircraft("LCtrl"),
        Some(Output::Axis(Control::LeftStickDown))
    );
    assert_eq!(aircraft("W"), Some(Output::Button(Control::RightTrigger)));
    assert_eq!(aircraft("S"), Some(Output::Button(Control::LeftTrigger)));
    assert_eq!(aircraft("Num8"), Some(Output::Axis(Control::LeftStickUp)));
    assert_eq!(
        aircraft("Space"),
        Some(Output::Button(Control::RightShoulder))
    );
    assert_eq!(aircraft("LAlt"), Some(Output::Button(Control::Right)));
    assert_eq!(aircraft("G"), Some(Output::Button(Control::LeftStickPress)));
    let bicycle = |name| table.output(Layer::Bicycle, key(name));
    assert_eq!(bicycle("W"), Some(Output::Button(Control::A)));
    assert_eq!(bicycle("Q"), Some(Output::Button(Control::RightTrigger)));
    assert_eq!(bicycle("E"), Some(Output::Button(Control::LeftStickPress)));
    let passenger = |name| table.output(Layer::Passenger, key(name));
    assert_eq!(
        passenger("Mouse1"),
        Some(Output::Button(Control::RightTrigger))
    );
    assert_eq!(passenger("W"), Some(Output::Axis(Control::LeftStickUp)));
}

/// Layers close to being on foot press the same buttons with the same
/// keys: Shift swims fast and opens the parachute; Q dives and fires
/// under the parachute; aiming, Q holds the shoulder as on foot and G
/// throws.
#[test]
fn inheritance() {
    let table = built("");
    assert_eq!(
        table.output(Layer::Swimming, key("LShift")),
        Some(Output::Button(Control::A))
    );
    assert_eq!(
        table.output(Layer::Parachute, key("LShift")),
        Some(Output::Button(Control::A))
    );
    assert_eq!(
        table.output(Layer::Parachute, key("Q")),
        Some(Output::Button(Control::RightShoulder))
    );
    assert_eq!(
        table.output(Layer::Parachute, key("Mouse1")),
        Some(Output::Button(Control::RightTrigger))
    );
    assert_eq!(
        table.output(Layer::Aiming, key("Q")),
        Some(Output::Button(Control::RightShoulder))
    );
    assert_eq!(
        table.output(Layer::Aiming, key("G")),
        Some(Output::HoldOnly(Control::RightShoulder))
    );
    assert_eq!(table.output(Layer::Aiming, key("LAlt")), None);
    for shoulder in ["X", "Left"] {
        assert_eq!(
            table.output(Layer::Aiming, key(shoulder)),
            Some(Output::Button(Control::Left)),
            "{shoulder} switches the shoulder while aiming"
        );
    }
    assert_eq!(
        table.output(Layer::Melee, key("Space")),
        Some(Output::Button(Control::X))
    );
    for opens in ["Space", "LShift"] {
        assert_eq!(
            table.output(Layer::Parachute, key(opens)),
            Some(Output::Button(Control::A)),
            "{opens} opens the parachute"
        );
    }
    assert_eq!(
        table.output(Layer::Melee, key("Mouse1")),
        Some(Output::Button(Control::B)),
        "a click attacks in a fist fight, where the trigger grapples"
    );
    assert_eq!(
        table.output(Layer::Melee, key("F")),
        Some(Output::Button(Control::RightTrigger))
    );
    assert_eq!(
        table.output(Layer::Melee, key("Mouse2")),
        Some(Output::Button(Control::LeftTrigger))
    );
    let changed =
        built("[controls.on_foot]\njump = [\"C\"]\nlook_behind = [\"V\"]\nview = [\"B\"]\n");
    assert_eq!(
        changed.output(Layer::Swimming, key("C")),
        Some(Output::Button(Control::X))
    );
    assert_eq!(
        changed.output(Layer::Aiming, key("C")),
        Some(Output::Button(Control::X))
    );
    assert_eq!(changed.output(Layer::Swimming, key("Space")), None);
}

/// Prompts show the first key of the action of exactly that press, and
/// the mouse for the stick the camera reads.
#[test]
fn prompt_keys() {
    let table = built("");
    let on_foot = Stack::Base(Layer::OnFoot, None);
    let shown = |stack, control, kind| table.keycap(stack, control, Some(kind)).map(Key::name);
    assert_eq!(shown(on_foot, Control::A, Kind::Tap), Some("LShift"));
    assert_eq!(shown(on_foot, Control::Y, Kind::Tap), Some("F"));
    assert_eq!(shown(on_foot, Control::Right, Kind::Tap), Some("G"));
    assert_eq!(shown(on_foot, Control::Right, Kind::Hold), Some("LAlt"));
    assert_eq!(
        shown(on_foot, Control::LeftShoulder, Kind::Hold),
        Some("Tab")
    );
    assert_eq!(
        shown(on_foot, Control::RightTrigger, Kind::Tap),
        Some("Mouse1")
    );
    assert_eq!(
        table.keycap(on_foot, Control::RightStickLeft, Some(Kind::Tap)),
        Some(Key::MOTION)
    );
    let driving = Stack::Base(Layer::Driving, None);
    assert_eq!(
        shown(driving, Control::RightShoulder, Kind::Tap),
        Some("Mouse1")
    );
    assert_eq!(shown(driving, Control::A, Kind::Hold), Some("Space"));
    let menu = Stack::Exclusive(Layer::Menu);
    assert_eq!(shown(menu, Control::A, Kind::Tap), Some("Enter"));
    assert_eq!(shown(menu, Control::Y, Kind::Tap), Some("Tab"));
    assert_eq!(shown(menu, Control::X, Kind::Tap), Some("Space"));
    assert_eq!(
        shown(menu, Control::RightStickDown, Kind::Tap),
        Some("WheelDown")
    );
}

/// Under every layout and in every stack, the key a prompt shows for a
/// button, the first of those that tap it, presses that button tapped and
/// held there, as the pad does, but a wheel notch, which only taps: so a
/// prompt asking to hold a button holds it with the key it shows, on foot,
/// in vehicles, with the phone, a wheel or a dialog up, in menus and on the
/// map alike.
#[test]
fn shown_keys_press_their_buttons_held_too() {
    for layout in Layout::ALL {
        let table = laid_out(layout);
        for stack in Stack::all() {
            for control in ALL_CONTROLS {
                let Some(shown) = table.keycap(stack, control, Some(Kind::Tap)) else {
                    continue;
                };
                if shown == Key::MOTION {
                    continue;
                }
                let output = table.slot(stack, shown).map(|slot| slot.output);
                let held = if shown.is_wheel() {
                    Kind::Tap
                } else {
                    Kind::Hold
                };
                for kind in [Kind::Tap, held] {
                    assert_eq!(
                        output.and_then(|output| output.covers(kind)),
                        Some(control),
                        "{layout:?} {stack:?} {control:?} shows {} {kind:?}",
                        shown.name()
                    );
                }
            }
        }
    }
}

/// Under every layout, the phone over any situation leaves each key a
/// prompt shows beneath, tapped or held, pressing the same button the same
/// way, so a prompt drawn as the phone comes up, or as its camera opens,
/// still names a key that works.
#[test]
fn the_phone_keeps_the_keys_prompts_show_beneath() {
    for layout in Layout::ALL {
        let table = laid_out(layout);
        for base in BASES {
            let beneath = Stack::Base(base, None);
            let phone = Stack::Base(base, Some(Layer::Phone));
            for control in ALL_CONTROLS {
                for kind in [Kind::Tap, Kind::Hold] {
                    let Some(shown) = table.keycap(beneath, control, Some(kind)) else {
                        continue;
                    };
                    if shown == Key::MOTION {
                        continue;
                    }
                    let output = table.slot(phone, shown).map(|slot| slot.output);
                    assert_eq!(
                        output.and_then(|output| output.covers(kind)),
                        Some(control),
                        "{layout:?} {base:?} {control:?} shows {} {kind:?}",
                        shown.name()
                    );
                }
            }
        }
    }
}

/// The phone camera's prompt to hold the right shoulder over a vehicle,
/// under the layout a profile starts with, shows Q on foot and aiming,
/// with the phone up or not, and Q held holds the shoulder in each.
#[test]
fn q_holds_the_shoulder_its_prompt_shows_it_for() {
    let table = Table::build(&Controls::default()).unwrap();
    for base in [Layer::OnFoot, Layer::Aiming] {
        for overlay in [None, Some(Layer::Phone)] {
            let stack = Stack::Base(base, overlay);
            assert_eq!(
                table.keycap(stack, Control::RightShoulder, Some(Kind::Tap)),
                Some(key("Q")),
                "{stack:?}"
            );
            let output = table.slot(stack, key("Q")).map(|slot| slot.output);
            assert_eq!(
                output.and_then(|output| output.covers(Kind::Hold)),
                Some(Control::RightShoulder),
                "{stack:?}"
            );
        }
    }
}

/// U and O pull the left and right triggers partway, and 7 and 8, 9 and 0
/// move how far, in every situation of the world: on foot, aiming, at the
/// wheel, on a bicycle and in the air; no prompt shows them for a trigger.
#[test]
fn squeezes_in_every_situation() {
    let table = built("");
    let (left, right) = (Control::LeftTrigger, Control::RightTrigger);
    for layer in [
        Layer::OnFoot,
        Layer::Aiming,
        Layer::Passenger,
        Layer::Driving,
        Layer::Bicycle,
        Layer::Aircraft,
        Layer::Swimming,
        Layer::Unknown,
    ] {
        let does = |name| table.output(layer, key(name));
        assert_eq!(does("U"), Some(Output::Squeeze(left)), "{layer:?}");
        assert_eq!(does("O"), Some(Output::Squeeze(right)), "{layer:?}");
        assert_eq!(does("7"), Some(Output::Trim(left, false)), "{layer:?}");
        assert_eq!(does("8"), Some(Output::Trim(left, true)), "{layer:?}");
        assert_eq!(does("9"), Some(Output::Trim(right, false)), "{layer:?}");
        assert_eq!(does("0"), Some(Output::Trim(right, true)), "{layer:?}");
        let stack = Stack::Base(layer, None);
        for control in [left, right] {
            for kind in [Kind::Tap, Kind::Hold] {
                let shown: Vec<&str> = table
                    .keycaps(stack, control, kind)
                    .iter()
                    .map(Key::name)
                    .collect();
                assert!(
                    !shown.iter().any(|name| ["U", "O"].contains(name)),
                    "{layer:?} {control:?} {kind:?} shows {shown:?}"
                );
            }
        }
    }
    assert_eq!(table.output(Layer::Menu, key("U")), None);
}

/// I4: a prompt of unknown kind shows a key only where tap and hold have
/// the same one.
#[test]
fn unknown_kind_is_honest() {
    let table = built("");
    let on_foot = Stack::Base(Layer::OnFoot, None);
    assert_eq!(
        table.keycap(on_foot, Control::LeftShoulder, None),
        Some(key("Tab"))
    );
    assert_eq!(table.keycap(on_foot, Control::Right, None), None);
    assert_eq!(
        table.keycap(on_foot, Control::RightTrigger, None),
        Some(key("Mouse1"))
    );
}

/// An overlay's keys win and hide the base layer's: in the wheel the
/// mouse buttons do nothing and the wheel steps through items.
#[test]
fn overlays_shadow() {
    let table = built("");
    let wheel = Stack::Base(Layer::OnFoot, Some(Layer::Wheel));
    assert_eq!(
        table.slot(wheel, key("Mouse1")).map(|slot| slot.output),
        Some(Output::Nothing)
    );
    assert_eq!(
        table
            .slot(wheel, key("W"))
            .map(|slot| (slot.output, slot.layer)),
        Some((Output::Axis(Control::LeftStickUp), Layer::OnFoot))
    );
    assert_eq!(
        table.keycap(wheel, Control::RightTrigger, Some(Kind::Tap)),
        Some(Key::WHEEL_DOWN)
    );
    assert_eq!(
        table.slot(Stack::Exclusive(Layer::TextEntry), key("W")),
        None
    );
}

/// Enter and Esc stay in menus whatever the file says: kept after the
/// keys given, and refused for anything else.
#[test]
fn menu_fallbacks() {
    let table = built("[controls.menu]\naccept = [\"N\"]\nback = []\n");
    let menu = Stack::Exclusive(Layer::Menu);
    let accept: Vec<Key> = table.keycaps(menu, Control::A, Kind::Tap).iter().collect();
    assert_eq!(accept, vec![key("N"), key("Enter")]);
    assert_eq!(
        table.slot(menu, key("Esc")).map(|slot| slot.output),
        Some(Output::Button(Control::B))
    );
    let refusals = refused("[controls.menu]\noption = [\"Enter\"]\n");
    assert_eq!(refusals.len(), 1);
    assert!(refusals[0].starts_with("line 2, column 11: Enter always does accept"));
}

/// Unknown actions, keys doing two things, Ravana's keys and holds on
/// the wheel are refused with where they are.
#[test]
fn refusals() {
    let typo = refused("[controls.driving]\nhandbrak = [\"Space\"]\n");
    assert_eq!(
        typo,
        vec![
            "line 2, column 1: \"handbrak\" is not an action of driving (did you mean \"handbrake\"?)"
        ]
    );
    let twice = refused("[controls.on_foot]\njump = [\"Q\"]\ncover = [\"Q\"]\n");
    assert_eq!(twice.len(), 1);
    assert!(twice[0].starts_with("line 3, column 10: Q does two things in on_foot"));
    let reserved = refused("[controls.on_foot]\njump = [\"F1\"]\n");
    assert!(reserved[0].contains("F1 is Ravana's own key"));
    let wheel = refused("[controls.on_foot]\nrest = [\"WheelUp\"]\n");
    assert!(wheel[0].contains("WheelUp cannot hold"));
    let empty = refused("[controls.text_entry]\nwhatever = [\"A\"]\n");
    assert!(empty[0].contains("text_entry has no actions"));
}

/// On the full map M and the right button go back, the middle button
/// presses the extra option and the side buttons the shoulders.
#[test]
fn the_map_takes_m_and_the_mouse_buttons() {
    let table = built("");
    for (name, control) in [
        ("M", Control::B),
        ("Mouse2", Control::B),
        ("Mouse3", Control::Y),
        ("Mouse4", Control::LeftShoulder),
        ("Mouse5", Control::RightShoulder),
    ] {
        assert_eq!(
            table
                .output(Layer::Map, key(name))
                .and_then(Output::control),
            Some(control),
            "{name}"
        );
    }
}

/// Swimming, Ctrl and Q dive on the right shoulder, Space surfaces on X and
/// Shift swims fast on A, in the standard layout.
#[test]
fn swimming_dives_surfaces_and_swims_fast() {
    let table = laid_out(Layout::Standard);
    for (name, control) in [
        ("LCtrl", Control::RightShoulder),
        ("Q", Control::RightShoulder),
        ("Space", Control::X),
        ("LShift", Control::A),
    ] {
        assert_eq!(
            table
                .output(Layer::Swimming, key(name))
                .and_then(Output::control),
            Some(control),
            "{name}"
        );
    }
}

/// Esc goes back over the game's pop-up screens and further pauses, where
/// the game's own keys have it cancel; in play, and over the phone, whose
/// keys leave Esc as beneath, it pauses.
#[test]
fn esc_goes_back_in_dialogs() {
    let table = built("");
    let on = |overlay| {
        table
            .slot(Stack::Base(Layer::OnFoot, overlay), key("Esc"))
            .and_then(|slot| slot.output.control())
    };
    assert_eq!(on(Some(Layer::Dialog)), Some(Control::B));
    assert_eq!(on(None), Some(Control::Menu));
    assert_eq!(on(Some(Layer::Phone)), Some(Control::Menu));
}

/// In menus a left click accepts, a right click goes back and the side
/// buttons switch tabs, as the shoulders do.
#[test]
fn menus_take_the_mouse_buttons() {
    let table = built("");
    for (name, control) in [
        ("Mouse1", Control::A),
        ("Mouse2", Control::B),
        ("Mouse4", Control::LeftShoulder),
        ("Mouse5", Control::RightShoulder),
    ] {
        assert_eq!(
            table
                .output(Layer::Menu, key(name))
                .and_then(Output::control),
            Some(control),
            "{name}"
        );
    }
}

/// In menus I, K, J and L hold the right stick up, down, left and right,
/// and on the full map I and K do, beside Home and End.
#[test]
fn menus_hold_the_right_stick_on_i_j_k_l() {
    let table = built("");
    for (name, control) in [
        ("I", Control::RightStickUp),
        ("K", Control::RightStickDown),
        ("J", Control::RightStickLeft),
        ("L", Control::RightStickRight),
    ] {
        for layer in [Layer::Menu, Layer::Map] {
            assert_eq!(
                table.output(layer, key(name)),
                Some(Output::Axis(control)),
                "{layer:?} {name}"
            );
        }
    }
    assert_eq!(
        table.output(Layer::Map, key("Home")),
        Some(Output::Axis(Control::RightStickUp))
    );
}

/// A key the file binds takes it from another action's default in that
/// situation, and says so, with whether that action is left with no key;
/// the defaults inheriting it give it up too.
#[test]
fn a_bound_key_takes_it_from_a_default() {
    let lines =
        |table: &Table| -> Vec<String> { table.taken().iter().map(ToString::to_string).collect() };
    let foot = built("[controls.on_foot]\njump = [\"Q\"]\n");
    assert!(foot.output(Layer::OnFoot, key("Q")).is_some());
    assert!(
        lines(&foot).contains(&String::from(
            "Q: your jump binding takes it from cover in on_foot, which now has no key"
        )),
        "{:?}",
        lines(&foot)
    );
    let menu = built("[controls.menu]\naccept = [\"K\"]\n");
    assert_eq!(
        menu.output(Layer::Menu, key("K")),
        Some(Output::Button(Control::A))
    );
    for layer in ["menu", "map"] {
        let line = format!("K: your accept binding takes it from scroll_down in {layer}");
        assert!(lines(&menu).contains(&line), "{:?}", lines(&menu));
    }
    assert_eq!(lines(&built("")), Vec::<String>::new());
}

/// Over a dialog Enter and the left button press A and Backspace and the
/// right button B, and every other key does what it does beneath.
#[test]
fn dialogs_accept_and_go_back() {
    let table = built("");
    let dialog = Stack::Base(Layer::OnFoot, Some(Layer::Dialog));
    let on_foot = Stack::Base(Layer::OnFoot, None);
    for (name, control) in [
        ("Enter", Control::A),
        ("Mouse1", Control::A),
        ("Backspace", Control::B),
        ("Mouse2", Control::B),
    ] {
        assert_eq!(
            table
                .slot(dialog, key(name))
                .map(|slot| slot.output)
                .and_then(Output::control),
            Some(control),
            "{name}"
        );
    }
    for name in ["W", "Space", "F"] {
        assert_eq!(
            table.slot(dialog, key(name)).map(|slot| slot.output),
            table.slot(on_foot, key(name)).map(|slot| slot.output),
            "{name}"
        );
    }
}

/// On foot Caps Lock is the one key that presses both sticks at once; a
/// situation without the special action has none.
#[test]
fn one_key_presses_both_sticks() {
    let table = built("");
    assert_eq!(
        table.both_sticks_key(Stack::Base(Layer::OnFoot, None)),
        Some(key("CapsLock"))
    );
    assert_eq!(
        table.both_sticks_key(Stack::Base(Layer::Driving, None)),
        None
    );
}

/// A changed key counts as a change and leaves the rest as they were.
#[test]
fn changes_are_counted() {
    let table = built("[controls.menu]\naccept = [\"Enter\", \"N\"]\n");
    assert_eq!(table.changes(), 1);
    assert_eq!(
        table.output(Layer::Menu, key("N")),
        Some(Output::Button(Control::A))
    );
    assert_eq!(built("").changes(), 0);
}

/// The table keeps which actions `[controls]` changed: the action the
/// file names, in the layer it names, and not the layers inheriting it.
#[test]
fn changes_are_kept() {
    let table = built("[controls.on_foot]\njump = [\"Space\", \"Mouse4\"]\n");
    let number = |layer: Layer, name: &str| {
        table
            .actions(layer)
            .iter()
            .position(|action| action.name == name)
            .unwrap()
    };
    let jump = number(Layer::OnFoot, "jump");
    assert!(table.changed(Layer::OnFoot, jump));
    assert!(!table.changed(Layer::OnFoot, number(Layer::OnFoot, "sprint")));
    assert!(!table.changed(Layer::Passenger, number(Layer::Passenger, "jump")));
    assert_eq!(
        table.bound(Layer::Passenger, number(Layer::Passenger, "jump")),
        [key("Space"), key("Mouse4")]
    );
    assert!(!table.changed(Layer::OnFoot, 1_000));
    let defaults = built("");
    assert!(
        (0..defaults.actions(Layer::OnFoot).len())
            .all(|action| !defaults.changed(Layer::OnFoot, action))
    );
}

/// I1 holds for tables built from random changes, whenever they build.
#[test]
fn random_changes_stay_sound() {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(below).unwrap()).unwrap()
    };
    let keys: Vec<Key> = Key::all().collect();
    let layers = [
        Layer::OnFoot,
        Layer::Aiming,
        Layer::Driving,
        Layer::Aircraft,
        Layer::Swimming,
        Layer::Wheel,
        Layer::Menu,
        Layer::Map,
    ];
    let reference = built("");
    let mut sound = 0;
    for _ in 0..300 {
        let mut text = String::new();
        for _ in 0..3 {
            let layer = layers[next(layers.len())];
            let actions = reference.actions(layer);
            let action = actions[next(actions.len())].name;
            let count = next(3) + 1;
            let names: Vec<String> = (0..count)
                .map(|_| format!("\"{}\"", keys[next(keys.len())].name()))
                .collect();
            let _ = writeln!(
                text,
                "[controls.{}]\n{action} = [{}]",
                layer.name(),
                names.join(", ")
            );
        }
        let (controls, problems) = parse(&text);
        if !problems.is_empty() {
            continue;
        }
        if let Ok(table) = Table::build(&controls) {
            assert_sound(&table);
            sound += 1;
        }
    }
    assert!(sound > 10, "only {sound} random tables built");
}

/// Published tables take turns and carry their generation.
#[test]
fn publishes() {
    let first = publish(built(""));
    let second = publish(built("[controls.menu]\naccept = [\"Enter\", \"N\"]\n"));
    assert!(second > first);
    assert!(current().generation() >= second);
}

/// The table of the defaults with `layout` on foot and in vehicles.
fn laid_out(layout: Layout) -> Table {
    let mut controls = Controls::default();
    controls.settings.layout = layout;
    controls.settings.vehicle_layout = layout;
    Table::build(&controls).unwrap()
}

/// In every layout the game offers, the series' PC keys press the buttons
/// the layout gives their actions: on foot `LShift` sprints, Space jumps,
/// `LCtrl` ducks and F gets into a vehicle; at the wheel F gets out, Space
/// pulls the handbrake, W accelerates and N and E sound the horn.
#[test]
fn keys_follow_every_layout() {
    for layout in Layout::ALL {
        let table = laid_out(layout);
        let place = |situation, game: &str| {
            layout::cells(layout, situation)
                .iter()
                .find(|cell| cell.tap == Some(game) || cell.hold == Some(game))
                .and_then(|cell| cell.place.control())
        };
        for (layer, situation, name, game) in [
            (Layer::OnFoot, Situation::OnFoot, "LShift", "SPRINT"),
            (Layer::OnFoot, Situation::OnFoot, "Space", "JUMP"),
            (Layer::OnFoot, Situation::OnFoot, "LCtrl", "DUCK"),
            (Layer::OnFoot, Situation::OnFoot, "F", "ENTER_INTERACT"),
            (Layer::Driving, Situation::Vehicle, "F", "VEHICLE_EXIT"),
            (
                Layer::Driving,
                Situation::Vehicle,
                "Space",
                "VEHICLE_HANDBRAKE",
            ),
            (
                Layer::Driving,
                Situation::Vehicle,
                "W",
                "VEHICLE_ACCELERATE",
            ),
            (Layer::Driving, Situation::Vehicle, "N", "VEHICLE_HORN"),
            (Layer::Driving, Situation::Vehicle, "E", "VEHICLE_HORN"),
        ] {
            let wanted = place(situation, game);
            assert!(wanted.is_some(), "{layout:?} has no {game}");
            assert_eq!(
                table.output(layer, key(name)).and_then(Output::control),
                wanted,
                "{layout:?}: {name} should press {game}"
            );
        }
    }
}

/// In every layout, each key the defaults give an action of a situation of
/// the world presses the button that action is on there: no default key
/// lands on another action's button in any layout.
#[test]
fn default_keys_land_on_their_actions() {
    for layout in Layout::ALL {
        let table = laid_out(layout);
        for layer in BASES {
            let actions = table.actions(layer);
            for (name, keys) in defaults::of(layer) {
                let Some(action) = actions.iter().find(|action| action.name == *name) else {
                    continue;
                };
                let wanted = match action.target {
                    Target::Press(control, _) | Target::Axis(control) => control,
                    Target::Walk
                    | Target::Sticks
                    | Target::FreeLook
                    | Target::Pointer
                    | Target::Squeeze(_)
                    | Target::Trim(..)
                    | Target::Native(_)
                    | Target::Nothing => continue,
                };
                for key_name in *keys {
                    assert_eq!(
                        table.output(layer, key(key_name)).and_then(Output::control),
                        Some(wanted),
                        "{layout:?} {layer:?}: {key_name} for {name}"
                    );
                }
            }
        }
    }
}

/// The layouts on foot and in vehicles are each their own: a table of the
/// standard layout on foot and the game's own in vehicles sprints with
/// `LShift` on A and gets out of a car with F on Y, the headlights on B.
#[test]
fn halves_take_their_own_layouts() {
    let mut controls = Controls::default();
    controls.settings.layout = Layout::Standard;
    controls.settings.vehicle_layout = Layout::Experimental;
    let table = Table::build(&controls).unwrap();
    assert_eq!(
        table
            .output(Layer::OnFoot, key("LShift"))
            .and_then(Output::control),
        Some(Control::A)
    );
    assert_eq!(
        table
            .output(Layer::Driving, key("H"))
            .and_then(Output::control),
        Some(Control::B)
    );
    assert_eq!(
        table
            .output(Layer::Driving, key("F"))
            .and_then(Output::control),
        Some(Control::Y)
    );
}

/// The mouse looks with the right stick and aims with the left trigger
/// under the game's own layout, and with the left stick and the right
/// trigger under the left-handed one, on foot; menus keep the right stick
/// and the left trigger.
#[test]
fn the_look_stick_and_aim_trigger_follow_the_layout_in_effect() {
    let on_foot = Stack::Base(Layer::OnFoot, None);
    let table = Table::build(&Controls::default()).unwrap();
    assert_eq!(
        table.look_controls(on_foot),
        (Stick::Right, Control::LeftTrigger)
    );
    let mut left = Controls::default();
    left.settings.layout = Layout::LeftHanded;
    let left = Table::build(&left).unwrap();
    assert_eq!(
        left.look_controls(on_foot),
        (Stick::Left, Control::RightTrigger)
    );
    assert_eq!(
        left.look_controls(Stack::Exclusive(Layer::Menu)),
        (Stick::Right, Control::LeftTrigger)
    );
}

/// Every pad button has a key in every situation of play, under every
/// layout the game offers: where a situation's own layout leaves a button
/// out, as the water's leaves out the interact button its prompts still
/// show, the key pressing it beneath presses it there too. Two buttons the
/// game's layouts leave unused have none, as the keys that would reach
/// them do the situation's own work: A in an aircraft, whose Space fires,
/// and X under a parachute in the standard layout, whose Space opens it.
#[test]
fn every_button_has_a_key_in_every_situation() {
    let unused = |layout: Layout, layer: Layer, button: Control| {
        matches!(
            (layout, layer, button),
            (_, Layer::Aircraft, Control::A) | (Layout::Standard, Layer::Parachute, Control::X)
        )
    };
    let buttons = [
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
    ];
    let layers = [
        Layer::OnFoot,
        Layer::Aiming,
        Layer::Passenger,
        Layer::Melee,
        Layer::Swimming,
        Layer::Parachute,
        Layer::Driving,
        Layer::Bicycle,
        Layer::Aircraft,
    ];
    let mut gaps = String::new();
    for layout in Layout::ALL {
        let (mut controls, problems) = parse("");
        assert_eq!(problems, Vec::new());
        controls.settings.layout = layout;
        controls.settings.vehicle_layout = layout;
        let table = Table::build(&controls).unwrap();
        for layer in layers {
            for button in buttons {
                let pressed = (0..crate::key::KEYS)
                    .filter_map(Key::from_index)
                    .any(|key| table.output(layer, key).and_then(Output::control) == Some(button));
                if !pressed && !unused(layout, layer, button) {
                    let _ = write!(gaps, "{layout:?} {layer:?} {button:?}; ");
                }
            }
        }
    }
    assert!(gaps.is_empty(), "buttons with no key: {gaps}");
}
