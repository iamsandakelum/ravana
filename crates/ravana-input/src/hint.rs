//! The game's own inputs its prompts name, and the key a prompt for each
//! shows. A prompt asks the game for the pad's button of one of its
//! inputs, and the input says which action of which situation the prompt
//! is for. In a situation of the world the prompt shows that action's
//! first key there, as the defaults or `[controls]` give it, when the
//! situation has the action; while the keys follow a menu or the map, the
//! action's first key in its own situation. An input not known here, an
//! action of another situation than the one the keys follow, or one the
//! game's layout places on another button than the one the game draws,
//! shows the key of the button in the situation in effect, as every prompt
//! did before.

use crate::action::{Control, Kind, Side, Target};
use crate::bindings::Table;
use crate::key::Key;
use crate::layer::Layer;

/// The most actions one input stands for.
pub const PLACES: usize = 3;

/// One of the game's inputs a prompt may name, and the actions it stands
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    /// Its name, as the game's text names it.
    pub name: &'static str,
    /// The hash the game names it by.
    pub hash: u32,
    /// The actions it stands for, each in its situation, the likeliest
    /// first.
    pub places: &'static [(Layer, &'static str)],
}

/// The input `name` standing for `places`.
const fn input(name: &'static str, places: &'static [(Layer, &'static str)]) -> Input {
    Input {
        name,
        hash: ravana_title::sites::name_hash(name),
        places,
    }
}

/// The game's inputs prompts know, with the actions of the README's tables
/// each stands for: on foot, at the wheel, on a bicycle and at the controls
/// of an aircraft. Inputs of situations Ravana does not read, and of menus,
/// are left to the button's key in the situation in effect.
pub const INPUTS: &[Input] = &[
    input("INPUT_NEXT_CAMERA", &[(Layer::OnFoot, "view")]),
    input("INPUT_SPRINT", &[(Layer::OnFoot, "sprint")]),
    input("INPUT_JUMP", &[(Layer::OnFoot, "jump")]),
    input(
        "INPUT_ENTER",
        &[(Layer::OnFoot, "enter_interact"), (Layer::Driving, "exit")],
    ),
    input("INPUT_CONTEXT", &[(Layer::OnFoot, "enter_interact")]),
    input("INPUT_CONTEXT_Y", &[(Layer::OnFoot, "enter_interact")]),
    input("INPUT_ATTACK", &[(Layer::OnFoot, "attack")]),
    input("INPUT_AIM", &[(Layer::OnFoot, "aim")]),
    input("INPUT_LOOK_BEHIND", &[(Layer::OnFoot, "look_behind")]),
    input("INPUT_PHONE", &[(Layer::OnFoot, "phone")]),
    input("INPUT_DUCK", &[(Layer::OnFoot, "duck")]),
    input("INPUT_TOGGLE_HOLSTER", &[(Layer::OnFoot, "holster")]),
    input("INPUT_SELECT_ITEM_WHEEL", &[(Layer::OnFoot, "loadout")]),
    input("INPUT_COVER", &[(Layer::OnFoot, "cover")]),
    input("INPUT_MELEE_ATTACK", &[(Layer::OnFoot, "melee")]),
    input("INPUT_MELEE_ATTACK_LIGHT", &[(Layer::OnFoot, "melee")]),
    input("INPUT_DETONATE", &[(Layer::OnFoot, "detonate")]),
    input("INPUT_HUD_SPECIAL", &[(Layer::OnFoot, "hud")]),
    input("INPUT_EXPAND_RADAR", &[(Layer::OnFoot, "hud")]),
    input(
        "INPUT_CHARACTER_WHEEL",
        &[(Layer::OnFoot, "switch_character")],
    ),
    input(
        "INPUT_SWITCH_CHARACTER",
        &[(Layer::OnFoot, "switch_character")],
    ),
    input(
        "INPUT_ON_FOOT_NEXT_RADIO",
        &[(Layer::OnFoot, "radio_toggle")],
    ),
    input("INPUT_MAP", &[(Layer::OnFoot, "map")]),
    input("INPUT_VEH_ACCELERATE", &[(Layer::Driving, "accelerate")]),
    input(
        "INPUT_VEH_CAR_ACCELERATE",
        &[(Layer::Driving, "accelerate")],
    ),
    input(
        "INPUT_VEH_BOAT_ACCELERATE",
        &[(Layer::Driving, "accelerate")],
    ),
    input("INPUT_VEH_BRAKE", &[(Layer::Driving, "brake")]),
    input("INPUT_VEH_CAR_BRAKE", &[(Layer::Driving, "brake")]),
    input("INPUT_VEH_BOAT_BRAKE", &[(Layer::Driving, "brake")]),
    input(
        "INPUT_VEH_MOVE_LEFT_ONLY",
        &[(Layer::Driving, "steer_left")],
    ),
    input(
        "INPUT_VEH_MOVE_RIGHT_ONLY",
        &[(Layer::Driving, "steer_right")],
    ),
    input(
        "INPUT_VEH_MOVE_UP_ONLY",
        &[(Layer::Driving, "lean_forward")],
    ),
    input("INPUT_VEH_MOVE_DOWN_ONLY", &[(Layer::Driving, "lean_back")]),
    input("INPUT_VEH_HANDBRAKE", &[(Layer::Driving, "handbrake")]),
    input(
        "INPUT_VEH_EXIT",
        &[
            (Layer::Driving, "exit"),
            (Layer::Bicycle, "dismount"),
            (Layer::Aircraft, "exit"),
        ],
    ),
    input("INPUT_VEH_HORN", &[(Layer::Driving, "horn")]),
    input("INPUT_VEH_HEADLIGHT", &[(Layer::Driving, "headlights")]),
    input("INPUT_VEH_DUCK", &[(Layer::Driving, "vehicle_duck")]),
    input(
        "INPUT_VEH_ATTACK",
        &[
            (Layer::Driving, "attack"),
            (Layer::Bicycle, "attack"),
            (Layer::Aircraft, "attack"),
        ],
    ),
    input(
        "INPUT_VEH_INDICATOR_LEFT",
        &[(Layer::Driving, "indicate_left")],
    ),
    input(
        "INPUT_VEH_INDICATOR_RIGHT",
        &[(Layer::Driving, "indicate_right")],
    ),
    input("INPUT_VEH_PUSHBIKE_PEDAL", &[(Layer::Bicycle, "pedal")]),
    input(
        "INPUT_VEH_PUSHBIKE_SPRINT",
        &[(Layer::Bicycle, "pedal_fast"), (Layer::Bicycle, "pedal")],
    ),
    input(
        "INPUT_VEH_PUSHBIKE_FRONT_BRAKE",
        &[(Layer::Bicycle, "brake_front")],
    ),
    input(
        "INPUT_VEH_PUSHBIKE_REAR_BRAKE",
        &[(Layer::Bicycle, "brake_rear"), (Layer::Bicycle, "brake")],
    ),
    input("INPUT_VEH_PUSHBIKE_BELL", &[(Layer::Bicycle, "bell")]),
    input("INPUT_VEH_PUSHBIKE_JUMP", &[(Layer::Bicycle, "bunnyhop")]),
    input(
        "INPUT_VEH_FLY_THROTTLE_UP",
        &[(Layer::Aircraft, "throttle_up")],
    ),
    input(
        "INPUT_VEH_PLANE_THROTTLE_UP",
        &[(Layer::Aircraft, "throttle_up")],
    ),
    input(
        "INPUT_VEH_FLY_THROTTLE_DOWN",
        &[(Layer::Aircraft, "throttle_down")],
    ),
    input(
        "INPUT_VEH_PLANE_THROTTLE_DOWN",
        &[(Layer::Aircraft, "throttle_down")],
    ),
    input("INPUT_VEH_FLY_YAW_LEFT", &[(Layer::Aircraft, "yaw_left")]),
    input("INPUT_VEH_PLANE_YAW_LEFT", &[(Layer::Aircraft, "yaw_left")]),
    input("INPUT_VEH_FLY_YAW_RIGHT", &[(Layer::Aircraft, "yaw_right")]),
    input(
        "INPUT_VEH_PLANE_YAW_RIGHT",
        &[(Layer::Aircraft, "yaw_right")],
    ),
    input(
        "INPUT_VEH_FLY_PITCH_UP_ONLY",
        &[(Layer::Aircraft, "pitch_forward")],
    ),
    input(
        "INPUT_VEH_PLANE_PITCH_UP_ONLY",
        &[(Layer::Aircraft, "pitch_forward")],
    ),
    input(
        "INPUT_VEH_FLY_PITCH_DOWN_ONLY",
        &[(Layer::Aircraft, "pitch_back")],
    ),
    input(
        "INPUT_VEH_PLANE_PITCH_DOWN_ONLY",
        &[(Layer::Aircraft, "pitch_back")],
    ),
    input(
        "INPUT_VEH_FLY_ROLL_LEFT_ONLY",
        &[(Layer::Aircraft, "roll_left")],
    ),
    input(
        "INPUT_VEH_PLANE_ROLL_LEFT_ONLY",
        &[(Layer::Aircraft, "roll_left")],
    ),
    input(
        "INPUT_VEH_FLY_ROLL_RIGHT_ONLY",
        &[(Layer::Aircraft, "roll_right")],
    ),
    input(
        "INPUT_VEH_PLANE_ROLL_RIGHT_ONLY",
        &[(Layer::Aircraft, "roll_right")],
    ),
    input("INPUT_VEH_FLY_ATTACK", &[(Layer::Aircraft, "attack")]),
    input("INPUT_VEH_PLANE_ATTACK", &[(Layer::Aircraft, "attack")]),
];

/// The input the game names by `hash`, if prompts know it.
#[must_use]
pub fn named(hash: u32) -> Option<&'static Input> {
    INPUTS.iter().find(|input| input.hash == hash)
}

/// The place of `hash` among [`INPUTS`], if prompts know it.
#[must_use]
pub fn position(hash: u32) -> Option<usize> {
    INPUTS.iter().position(|input| input.hash == hash)
}

/// The situation whose actions a layer's prompts look up: on foot for a
/// passenger seat and a situation Ravana cannot read, whose actions are on
/// foot's.
const fn family(layer: Layer) -> Layer {
    match layer {
        Layer::Passenger | Layer::Unknown => Layer::OnFoot,
        other => other,
    }
}

/// The control `layer`'s action `name` presses, the press it is, and the
/// first of its keys that makes that press there; `None` for an action the
/// layer does not have, of no single control, or with no key.
#[must_use]
fn action_key(table: &Table, layer: Layer, name: &str) -> Option<(Control, Kind, Key)> {
    let actions = table.actions(layer);
    let index = actions.iter().position(|action| action.name == name)?;
    let (control, kind) = match actions[index].target {
        Target::Press(control, Side::Hold) => (control, Kind::Hold),
        Target::Press(control, _) | Target::Axis(control) => (control, Kind::Tap),
        Target::Walk | Target::Nothing => return None,
    };
    let key = table.bound(layer, index).iter().copied().find(|key| {
        table
            .output(layer, *key)
            .and_then(|output| output.covers(kind))
            == Some(control)
    })?;
    Some((control, kind, key))
}

/// Whether `layer` is a situation of the world, as against a menu, the
/// map, typing or Ravana's own menu.
const fn of_the_world(layer: Layer) -> bool {
    matches!(layer.kind(), crate::layer::Kind::Base)
}

/// The actions `input` stands for while the keys follow `base`, each as
/// the situation it is looked up in and the control, press and key of it
/// there, in the order a prompt prefers them: in a situation of the world
/// only those of `base`'s own situation, looked up in `base` itself, so
/// the key named presses the prompt's button there; while the keys follow
/// a menu, the map, typing or Ravana's own menu, every one, as a prompt of
/// the world drawn then is for the world.
#[must_use]
pub fn choices(table: &Table, input: &Input, base: Layer) -> Vec<(Layer, Control, Kind, Key)> {
    let home = family(base);
    let world = of_the_world(home);
    input
        .places
        .iter()
        .filter(|(layer, _)| !world || *layer == home)
        .map(|(layer, name)| (if *layer == home { base } else { *layer }, *name))
        .filter_map(|(layer, name)| {
            action_key(table, layer, name).map(|(control, kind, key)| (layer, control, kind, key))
        })
        .take(PLACES)
        .collect()
}

/// The key a prompt for `input` shows while the keys follow `base`, the
/// game drawing it as the pad's `control`, with the situation it comes
/// from: the first of [`choices`] that presses `control`; `None` when none
/// does, so the prompt shows the button's key in the situation in effect.
#[must_use]
pub fn keycap(table: &Table, input: &Input, control: Control, base: Layer) -> Option<(Layer, Key)> {
    choices(table, input, base)
        .into_iter()
        .find(|(_, pressed, _, _)| *pressed == control)
        .map(|(layer, _, _, key)| (layer, key))
}

#[cfg(test)]
mod tests;
