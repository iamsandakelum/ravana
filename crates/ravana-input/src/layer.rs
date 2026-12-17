//! The situations the keys follow, as layers: one base layer for what the
//! player is doing, an overlay such as the weapon wheel on top of it, or a
//! layer that takes every key, such as a menu. Each layer knows its
//! actions and which layer it inherits keys from.

use crate::action::{self, Action, Control, Side, Stick, Target};
use crate::layout::{self, Layout, Place, Situation};
use crate::native::Native;

/// A layer of keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// On foot.
    OnFoot,
    /// On foot, aiming, as the game says.
    Aiming,
    /// In a vehicle someone else drives.
    Passenger,
    /// Driving a car, boat or motorbike.
    Driving,
    /// Riding a bicycle.
    Bicycle,
    /// Flying.
    Aircraft,
    /// Swimming.
    Swimming,
    /// Under a parachute.
    Parachute,
    /// In a fist fight.
    Melee,
    /// A situation Ravana cannot read, such as a build it does not know.
    Unknown,
    /// The weapon, equipment or radio wheel, over a base layer.
    Wheel,
    /// The phone, over a base layer.
    Phone,
    /// A dialog or one of the game's further pauses, over a base layer:
    /// its keys accept and go back, every other key does what it does
    /// beneath.
    Dialog,
    /// A menu or the front end: takes every key.
    Menu,
    /// The full map: takes every key.
    Map,
    /// Typing text: takes every key.
    TextEntry,
    /// Ravana's own menu: takes every key.
    Overlay,
}

/// Every layer, in the order `ravana.toml` and `ravana controls` list
/// them.
pub const LAYERS: [Layer; 17] = [
    Layer::OnFoot,
    Layer::Aiming,
    Layer::Passenger,
    Layer::Driving,
    Layer::Bicycle,
    Layer::Aircraft,
    Layer::Swimming,
    Layer::Parachute,
    Layer::Melee,
    Layer::Unknown,
    Layer::Wheel,
    Layer::Phone,
    Layer::Dialog,
    Layer::Menu,
    Layer::Map,
    Layer::TextEntry,
    Layer::Overlay,
];

/// The base layers.
pub const BASES: [Layer; 10] = [
    Layer::OnFoot,
    Layer::Aiming,
    Layer::Passenger,
    Layer::Driving,
    Layer::Bicycle,
    Layer::Aircraft,
    Layer::Swimming,
    Layer::Parachute,
    Layer::Melee,
    Layer::Unknown,
];

/// How a layer takes keys from the layer it inherits from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inherit {
    /// An action takes the keys of the parent's action of the same name.
    ByName,
    /// An action takes the keys of the parent's action on the same
    /// control, else of the same name: a key keeps pressing the same
    /// button across closely related situations.
    ByControl,
}

/// What the input system shows the game when the layer is on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A base layer.
    Base,
    /// Over a base layer: its keys win, the rest fall through.
    Overlay,
    /// Takes every key.
    Exclusive,
}

impl Layer {
    /// Its name in `ravana.toml`, as the table `[controls.<name>]`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OnFoot => "on_foot",
            Self::Aiming => "aiming",
            Self::Passenger => "passenger",
            Self::Driving => "driving",
            Self::Bicycle => "bicycle",
            Self::Aircraft => "aircraft",
            Self::Swimming => "swimming",
            Self::Parachute => "parachute",
            Self::Melee => "melee",
            Self::Unknown => "unknown",
            Self::Wheel => "wheel",
            Self::Phone => "phone",
            Self::Dialog => "dialog",
            Self::Menu => "menu",
            Self::Map => "map",
            Self::TextEntry => "text_entry",
            Self::Overlay => "overlay",
        }
    }

    /// The situation in words, as `ravana controls` names its keys: on
    /// foot, aiming and so on; the layer of a situation Ravana cannot read
    /// is unsure.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::OnFoot => "on foot",
            Self::Aiming => "aiming",
            Self::Passenger => "passenger",
            Self::Driving => "driving",
            Self::Bicycle => "bicycle",
            Self::Aircraft => "aircraft",
            Self::Swimming => "swimming",
            Self::Parachute => "parachute",
            Self::Melee => "melee",
            Self::Unknown => "unsure",
            Self::Wheel => "wheel",
            Self::Phone => "phone",
            Self::Dialog => "dialog",
            Self::Menu => "menu",
            Self::Map => "map",
            Self::TextEntry => "typing",
            Self::Overlay => "overlay",
        }
    }

    /// The layer `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        LAYERS.iter().copied().find(|layer| layer.name() == name)
    }

    /// Its place among [`LAYERS`].
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Whether it is a base layer, an overlay or takes every key.
    #[must_use]
    pub const fn kind(self) -> Kind {
        match self {
            Self::Wheel | Self::Phone | Self::Dialog => Kind::Overlay,
            Self::Menu | Self::Map | Self::TextEntry | Self::Overlay => Kind::Exclusive,
            _ => Kind::Base,
        }
    }

    /// The layer it inherits keys from, and how.
    #[must_use]
    pub const fn parent(self) -> Option<(Self, Inherit)> {
        match self {
            Self::Aiming
            | Self::Passenger
            | Self::Swimming
            | Self::Parachute
            | Self::Melee
            | Self::Unknown => Some((Self::OnFoot, Inherit::ByControl)),
            Self::Driving => Some((Self::OnFoot, Inherit::ByName)),
            Self::Bicycle | Self::Aircraft => Some((Self::Driving, Inherit::ByName)),
            Self::Map => Some((Self::Menu, Inherit::ByName)),
            _ => None,
        }
    }

    /// The game's situation whose layout gives its actions.
    #[must_use]
    pub const fn situation(self) -> Option<Situation> {
        match self {
            Self::OnFoot | Self::Passenger | Self::Unknown => Some(Situation::OnFoot),
            Self::Aiming => Some(Situation::OnFootAim),
            Self::Driving => Some(Situation::Vehicle),
            Self::Bicycle => Some(Situation::Bicycle),
            Self::Aircraft => Some(Situation::Aircraft),
            Self::Swimming => Some(Situation::Swimming),
            Self::Parachute => Some(Situation::Parachute),
            Self::Melee => Some(Situation::Melee),
            _ => None,
        }
    }

    /// The game's situations the game may be in while Ravana reads this
    /// layer: on foot, the game can aim without the aim key held.
    #[must_use]
    pub const fn could_be(self) -> &'static [Situation] {
        match self {
            Self::OnFoot | Self::Passenger | Self::Unknown => {
                &[Situation::OnFoot, Situation::OnFootAim]
            }
            Self::Aiming => &[Situation::OnFootAim],
            Self::Driving => &[Situation::Vehicle],
            Self::Bicycle => &[Situation::Bicycle],
            Self::Aircraft => &[Situation::Aircraft],
            Self::Swimming => &[Situation::Swimming],
            Self::Parachute => &[Situation::Parachute],
            Self::Melee => &[Situation::Melee],
            _ => &[],
        }
    }

    /// Whether keys pushing the left stick two ways at once reach its rim
    /// rather than its corner: on foot and in menus, not in vehicles,
    /// where the stick steers and leans at once.
    #[must_use]
    pub const fn round_stick(self) -> bool {
        !matches!(self, Self::Driving | Self::Bicycle | Self::Aircraft)
    }
}

/// The game's View button's meaning, which a setting of the game chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewButton {
    /// The View button changes the camera's distance.
    #[default]
    Camera,
    /// The View button opens the map.
    Map,
}

/// The actions of `layer` under `layout`, the View button meaning
/// `view`, in the order their keys are listed and shown.
#[must_use]
pub fn actions(layer: Layer, layout: Layout, view: ViewButton) -> Vec<Action> {
    let mut actions = match layer.situation() {
        Some(situation) => game_actions(layout, situation),
        None => own_actions(layer),
    };
    if layer.kind() == Kind::Base {
        let map = match view {
            ViewButton::Map => Control::View,
            ViewButton::Camera => Control::Menu,
        };
        actions.push(action("map", Target::Press(map, Side::Both)));
        actions.extend(squeezes());
    }
    if matches!(
        layer,
        Layer::OnFoot | Layer::Aiming | Layer::Passenger | Layer::Melee | Layer::Unknown
    ) {
        actions.push(action("walk", Target::Walk));
        actions.push(action("special", Target::Sticks));
        actions.push(action("pointer", Target::Pointer));
    }
    if matches!(layer, Layer::Driving | Layer::Aircraft) {
        actions.push(action("free_look", Target::FreeLook));
    }
    if layer == Layer::OnFoot {
        actions.push(action("next_weapon", Target::Native(Native::NextWeapon)));
        actions.push(action(
            "previous_weapon",
            Target::Native(Native::PreviousWeapon),
        ));
    }
    if layer == Layer::Driving {
        actions.push(action("vehicle_aim", Target::Native(Native::VehicleAim)));
    }
    if layer == Layer::Unknown {
        actions.push(action("back", Target::Press(Control::B, Side::Both)));
    }
    actions.extend(carried(layer, layout, view, &actions));
    actions
}

/// The presses of the layer `layer` inherits from, under `layout` and
/// `view`, on buttons none of its own `actions` uses: a base layer whose
/// situation's layout leaves a button out keeps the keys pressing it
/// beneath, as the water keeps the interact button its prompts show, so
/// every button has a key in every situation of play.
fn carried(layer: Layer, layout: Layout, view: ViewButton, own: &[Action]) -> Vec<Action> {
    let Some((parent, _)) = layer.parent().filter(|_| layer.kind() == Kind::Base) else {
        return Vec::new();
    };
    let used: Vec<Control> = own
        .iter()
        .filter_map(|known| known.target.control())
        .collect();
    actions(parent, layout, view)
        .into_iter()
        .filter(|known| matches!(known.target, Target::Press(..)))
        .filter(|known| {
            known
                .target
                .control()
                .is_some_and(|control| !used.contains(&control))
        })
        .filter(|known| own.iter().all(|mine| mine.name != known.name))
        .collect()
}

/// An action.
const fn action(name: &'static str, target: Target) -> Action {
    Action { name, target }
}

/// The actions that pull either trigger partway, for the game's trigger
/// puzzles and a gentle throttle, and move how far: in every situation of
/// the world.
const fn squeezes() -> [Action; 6] {
    let (left, right) = (Control::LeftTrigger, Control::RightTrigger);
    [
        action("squeeze_lt", Target::Squeeze(left)),
        action("squeeze_rt", Target::Squeeze(right)),
        action("squeeze_lt_less", Target::Trim(left, false)),
        action("squeeze_lt_more", Target::Trim(left, true)),
        action("squeeze_rt_less", Target::Trim(right, false)),
        action("squeeze_rt_more", Target::Trim(right, true)),
    ]
}

/// The actions of the game's layout for `situation`: one for each
/// meaning of a place, a stick's split into its four directions.
fn game_actions(layout: Layout, situation: Situation) -> Vec<Action> {
    let mut actions: Vec<Action> = Vec::with_capacity(32);
    let mut add = |found: Action| {
        if actions.iter().all(|known| known.name != found.name) {
            actions.push(found);
        }
    };
    for cell in layout::cells(layout, situation) {
        if let Some(control) = cell.place.control() {
            let tap = cell.tap.and_then(action::named);
            let hold = cell.hold.and_then(action::named);
            match (tap, hold) {
                (Some(tap), Some(hold)) if tap != hold => {
                    add(action(tap, Target::Press(control, Side::Tap)));
                    add(action(hold, Target::Press(control, Side::Hold)));
                }
                (Some(name), _) | (None, Some(name)) => {
                    add(action(name, Target::Press(control, Side::Both)));
                }
                (None, None) => {}
            }
            continue;
        }
        let stick = if cell.place == Place::LeftStick {
            Stick::Left
        } else {
            Stick::Right
        };
        if let Some(names) = cell.tap.and_then(action::stick_named) {
            for (name, control) in names.into_iter().zip(Control::directions(stick)) {
                add(action(name, Target::Axis(control)));
            }
        }
    }
    actions
}

/// The actions of a layer the game's layouts do not cover.
fn own_actions(layer: Layer) -> Vec<Action> {
    let press = |name, control| action(name, Target::Press(control, Side::Both));
    let axis = |name, control| action(name, Target::Axis(control));
    match layer {
        Layer::Menu | Layer::Map => vec![
            press("accept", Control::A),
            press("back", Control::B),
            press("option", Control::X),
            press("extra", Control::Y),
            press("tab_left", Control::LeftShoulder),
            press("tab_right", Control::RightShoulder),
            press("page_left", Control::LeftTrigger),
            press("page_right", Control::RightTrigger),
            press("press_left_stick", Control::LeftStickPress),
            press("press_right_stick", Control::RightStickPress),
            press("pause", Control::Menu),
            press("select", Control::View),
            press("up", Control::Up),
            press("down", Control::Down),
            press("left", Control::Left),
            press("right", Control::Right),
            axis("move_forward", Control::LeftStickUp),
            axis("move_back", Control::LeftStickDown),
            axis("move_left", Control::LeftStickLeft),
            axis("move_right", Control::LeftStickRight),
            axis("scroll_up", Control::RightStickUp),
            axis("scroll_down", Control::RightStickDown),
            axis("scroll_left", Control::RightStickLeft),
            axis("scroll_right", Control::RightStickRight),
        ],
        Layer::Wheel => vec![
            press("next_item", Control::RightTrigger),
            press("previous_item", Control::LeftTrigger),
            press("next_panel", Control::RightShoulder),
            press("previous_panel", Control::LeftShoulder),
            axis("list_up", Control::RightStickUp),
            axis("list_down", Control::RightStickDown),
            action("ignore", Target::Nothing),
        ],
        Layer::Phone => vec![
            press("select", Control::A),
            press("back", Control::B),
            press("option", Control::X),
            press("extra", Control::Y),
            press("up", Control::Up),
            press("down", Control::Down),
            press("left", Control::Left),
            press("right", Control::Right),
        ],
        Layer::Dialog => vec![press("accept", Control::A), press("back", Control::B)],
        _ => Vec::new(),
    }
}

/// A stack of layers in effect: a base layer with an overlay or none, or
/// a layer that takes every key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stack {
    /// A base layer, with the overlay over it if any.
    Base(Layer, Option<Layer>),
    /// A layer that takes every key.
    Exclusive(Layer),
}

/// How many stacks there are.
pub const STACKS: usize = BASES.len() * 4 + 4;

impl Stack {
    /// Its place among the [`STACKS`].
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::Base(base, overlay) => {
                let row = match overlay {
                    Some(Layer::Wheel) => 1,
                    Some(Layer::Phone) => 2,
                    Some(Layer::Dialog) => 3,
                    _ => 0,
                };
                row * BASES.len() + base.index().min(BASES.len() - 1)
            }
            Self::Exclusive(layer) => {
                BASES.len() * 4
                    + match layer {
                        Layer::Map => 1,
                        Layer::TextEntry => 2,
                        Layer::Overlay => 3,
                        _ => 0,
                    }
            }
        }
    }

    /// Every stack, in index order.
    #[must_use]
    pub fn all() -> Vec<Self> {
        let mut stacks = Vec::with_capacity(STACKS);
        for overlay in [
            None,
            Some(Layer::Wheel),
            Some(Layer::Phone),
            Some(Layer::Dialog),
        ] {
            stacks.extend(BASES.iter().map(|base| Self::Base(*base, overlay)));
        }
        stacks.extend(
            [Layer::Menu, Layer::Map, Layer::TextEntry, Layer::Overlay]
                .into_iter()
                .map(Self::Exclusive),
        );
        stacks
    }

    /// Its layers, the top first.
    #[must_use]
    pub fn layers(self) -> Vec<Layer> {
        match self {
            Self::Base(base, Some(overlay)) => vec![overlay, base],
            Self::Base(base, None) => vec![base],
            Self::Exclusive(layer) => vec![layer],
        }
    }

    /// The layer at the bottom, whose keys every other falls through to.
    #[must_use]
    pub const fn base(self) -> Layer {
        match self {
            Self::Base(base, _) | Self::Exclusive(base) => base,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LAYERS, Layer, STACKS, Stack, ViewButton, actions};
    use crate::action::{Control, Side, Target};
    use crate::layout::Layout;

    /// Layers name themselves, in words too, each apart from the others,
    /// lower case and short enough for a row's name; stacks index
    /// themselves.
    #[test]
    fn names_and_indices() {
        for (index, layer) in LAYERS.iter().enumerate() {
            assert_eq!(layer.index(), index);
            assert_eq!(Layer::named(layer.name()), Some(*layer));
            let words = layer.words();
            assert!(words.chars().count() <= 11, "{words}");
            assert_eq!(words, words.to_lowercase());
            assert_eq!(
                LAYERS.iter().filter(|other| other.words() == words).count(),
                1,
                "{words}"
            );
        }
        assert_eq!(Layer::OnFoot.words(), "on foot");
        assert_eq!(Layer::Unknown.words(), "unsure");
        let all = Stack::all();
        assert_eq!(all.len(), STACKS);
        for (index, stack) in all.iter().enumerate() {
            assert_eq!(stack.index(), index);
        }
    }

    /// On foot, a place with a tap and a different hold gives two
    /// actions; a place with one meaning, one; sticks split four ways.
    #[test]
    fn on_foot_actions() {
        let all = actions(Layer::OnFoot, Layout::Standard, ViewButton::Camera);
        let target = |name: &str| {
            all.iter()
                .find(|action| action.name == name)
                .unwrap()
                .target
        };
        assert_eq!(
            target("holster"),
            Target::Press(Control::LeftShoulder, Side::Tap)
        );
        assert_eq!(
            target("loadout"),
            Target::Press(Control::LeftShoulder, Side::Hold)
        );
        assert_eq!(
            target("aim"),
            Target::Press(Control::LeftTrigger, Side::Both)
        );
        assert_eq!(
            target("cover"),
            Target::Press(Control::RightShoulder, Side::Both)
        );
        assert_eq!(target("move_left"), Target::Axis(Control::LeftStickLeft));
        assert_eq!(target("look_up"), Target::Axis(Control::RightStickUp));
        assert_eq!(target("map"), Target::Press(Control::Menu, Side::Both));
        let names: Vec<_> = all.iter().map(|action| action.name).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        let map_view = actions(Layer::OnFoot, Layout::Standard, ViewButton::Map);
        let map = map_view.iter().find(|action| action.name == "map").unwrap();
        assert_eq!(map.target, Target::Press(Control::View, Side::Both));
    }

    /// Driving and the menu have their own actions; the wheel swallows.
    #[test]
    fn other_layers() {
        let driving = actions(Layer::Driving, Layout::Standard, ViewButton::Camera);
        assert!(driving.iter().any(|action| action.name == "handbrake"
            && action.target == Target::Press(Control::A, Side::Both)));
        assert!(driving.iter().any(|action| action.name == "steer_left"));
        let menu = actions(Layer::Menu, Layout::Standard, ViewButton::Camera);
        assert_eq!(menu.len(), 24);
        let wheel = actions(Layer::Wheel, Layout::Standard, ViewButton::Camera);
        assert!(wheel.iter().any(|action| action.target == Target::Nothing));
        assert_eq!(
            actions(Layer::TextEntry, Layout::Standard, ViewButton::Camera),
            Vec::new()
        );
    }
}
