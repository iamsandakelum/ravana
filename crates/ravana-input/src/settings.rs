//! The `[controls]` part of `ravana.toml`: how prompts and the mouse
//! behave, and the keys changed from the defaults, layer by layer. Every
//! mistake is reported with its line and column, and nothing in a file
//! with mistakes is used.

use std::ops::Range;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::key::Key;
use crate::layer::{Layer, ViewButton};
use crate::layout::{Family, Layout};

/// Which device's buttons prompts show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Prompts {
    /// The device used last.
    #[default]
    Auto,
    /// Always the keyboard and mouse.
    Keyboard,
    /// Always the controller.
    Controller,
    /// Always a PlayStation pad's buttons.
    PlayStation,
}

/// What the mouse moves in a seat it can fly or steer from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseIn {
    /// The camera, as in every other seat.
    #[default]
    Camera,
    /// The left stick: the mouse flies or steers, and the free-look key
    /// hands it back to the camera while held.
    Stick,
}

/// What the left button does on foot with empty hands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnarmedClick {
    /// It punches: the melee action's button is pressed with it.
    #[default]
    Melee,
    /// It only attacks, as with a weapon.
    Attack,
}

/// What the mouse's pointer does in menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuCursor {
    /// Hidden and kept in the window; the mouse's buttons and wheel work.
    #[default]
    Hidden,
    /// Free to leave the window, as on the desktop.
    Free,
}

/// How the aim key aims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aim {
    /// While held.
    #[default]
    Hold,
    /// Pressed once to aim, again to stop.
    Toggle,
}

/// When a vehicle's camera swings back behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Recentre {
    /// Never while the mouse looks around.
    Never,
    /// Once the mouse has been still a while.
    #[default]
    AfterIdle,
    /// Whenever the game would.
    Always,
}

/// The mouse's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mouse {
    /// Turn per count of motion, in steps of 0.022 degrees as most PC
    /// games count it: at 4, a whole turn takes 4091 counts.
    pub sensitivity: f32,
    /// Times the sensitivity while aiming.
    pub aiming: f32,
    /// Times the sensitivity in vehicles.
    pub vehicles: f32,
    /// Whether moving the mouse up looks down.
    pub invert_y: bool,
    /// Whether zooming in slows the mouse, as it slows the stick.
    pub zoom_slows: bool,
    /// When a vehicle's camera swings back.
    pub recentre: Recentre,
    /// Seconds the mouse is still before it does.
    pub recentre_after: f32,
    /// How fast the mouse moves the wheels' pointer.
    pub wheel_cursor: f32,
    /// What the mouse moves in the pilot's seat.
    pub flight: MouseIn,
    /// What the mouse moves at the wheel.
    pub steering: MouseIn,
    /// What the left button does on foot with empty hands.
    pub unarmed_click: UnarmedClick,
}

impl Default for Mouse {
    /// The settings Ravana starts with.
    fn default() -> Self {
        Self {
            sensitivity: 4.0,
            aiming: 1.0,
            vehicles: 1.0,
            invert_y: false,
            zoom_slows: true,
            recentre: Recentre::AfterIdle,
            recentre_after: 1.5,
            wheel_cursor: 1.0,
            flight: MouseIn::Camera,
            steering: MouseIn::Camera,
            unarmed_click: UnarmedClick::Melee,
        }
    }
}

/// Every setting of `[controls]` but the keys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Which device's buttons prompts show.
    pub prompts: Prompts,
    /// What the pointer does in menus.
    pub menu_cursor: MenuCursor,
    /// What the game's View button does, as the game's settings say.
    pub view_button: ViewButton,
    /// The pad layout on foot, as the game's settings choose it: the one
    /// the keys start with, until the game's own prompts show it.
    pub layout: Layout,
    /// The pad layout in vehicles, as [`Settings::layout`] is on foot.
    pub vehicle_layout: Layout,
    /// How the aim key aims.
    pub aim: Aim,
    /// Seconds a key held for a long press keeps the button down at
    /// least.
    pub hold_time: f32,
    /// How far the walk key lets keys push the left stick, of 1.
    pub walk_scale: f32,
    /// Whether the game's first-person view is asked for, as the file
    /// sets it; F7 switches it in between.
    pub first_person: bool,
    /// The mouse.
    pub mouse: Mouse,
}

impl Default for Settings {
    /// The settings Ravana starts with.
    fn default() -> Self {
        Self {
            prompts: Prompts::Auto,
            menu_cursor: MenuCursor::Hidden,
            view_button: ViewButton::Camera,
            layout: Layout::Experimental,
            vehicle_layout: Layout::Experimental,
            aim: Aim::Hold,
            hold_time: 0.5,
            walk_scale: 0.4,
            first_person: false,
            mouse: Mouse::default(),
        }
    }
}

impl Settings {
    /// The pad layout of `family`.
    #[must_use]
    pub(crate) const fn layout_of(&self, family: Family) -> Layout {
        match family {
            Family::OnFoot => self.layout,
            Family::Vehicle => self.vehicle_layout,
        }
    }

    /// Makes `layout` the pad layout of `family`.
    pub(crate) const fn set_layout(&mut self, family: Family, layout: Layout) {
        match family {
            Family::OnFoot => self.layout = layout,
            Family::Vehicle => self.vehicle_layout = layout,
        }
    }

    /// The pad layout `layer`'s actions come from: that of the half of the
    /// controls its situation belongs to, on foot's for a layer the game's
    /// layouts do not cover.
    #[must_use]
    pub(crate) fn layout_for(&self, layer: Layer) -> Layout {
        layer.situation().map_or(self.layout, |situation| {
            self.layout_of(Family::of(situation))
        })
    }
}

/// The keys of one action, changed from the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The layer.
    pub layer: Layer,
    /// The action's name.
    pub action: String,
    /// Where the file names the action.
    pub span: Range<usize>,
    /// The keys, each with where the file names it; none unbinds.
    pub keys: Vec<(Key, Range<usize>)>,
}

/// Everything `[controls]` says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Controls {
    /// The settings.
    pub settings: Settings,
    /// The keys changed.
    pub changes: Vec<Change>,
}

/// A mistake in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// What is wrong.
    pub message: String,
    /// Where, as bytes of the file, when it is anywhere in particular.
    pub span: Option<Range<usize>>,
}

impl Problem {
    /// A mistake at `span`.
    pub(crate) fn at(span: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: Some(span),
        }
    }

    /// Where the mistake is in `text`: its line and its column, each
    /// counted from 1; `None` when it is nowhere in particular.
    #[must_use]
    pub fn place(&self, text: &str) -> Option<(usize, usize)> {
        let span = self.span.as_ref()?;
        let before = text.get(..span.start.min(text.len())).unwrap_or("");
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count())
            + 1;
        Some((line, column))
    }

    /// The mistake with its line and column in `text`.
    #[must_use]
    pub fn describe(&self, text: &str) -> String {
        match self.place(text) {
            Some((line, column)) => format!("line {line}, column {column}: {}", self.message),
            None => self.message.clone(),
        }
    }
}

/// The keys of an action at most.
pub const KEYS_PER_ACTION: usize = 4;

/// Reads `[controls]` from the whole of `text`, a `ravana.toml`: the
/// settings and changes it makes, and every mistake in it.
#[must_use]
pub fn parse(text: &str) -> (Controls, Vec<Problem>) {
    let mut controls = Controls::default();
    let mut problems = Vec::new();
    let root = match DeTable::parse(text) {
        Ok(root) => root,
        Err(error) => {
            let span = error.span().unwrap_or(0..0);
            problems.push(Problem::at(span, error.message().trim().to_owned()));
            return (controls, problems);
        }
    };
    let Some(section) = root.get_ref().get("controls") else {
        return (controls, problems);
    };
    let Some(table) = section.get_ref().as_table() else {
        problems.push(Problem::at(section.span(), "controls is not a table"));
        return (controls, problems);
    };
    for (name, value) in table {
        let key = name.get_ref().as_ref();
        if let Some(layer) = Layer::named(key) {
            read_layer(layer, value, &mut controls.changes, &mut problems);
        } else if key == "mouse" {
            read_mouse(value, &mut controls.settings.mouse, &mut problems);
        } else {
            read_setting(
                key,
                name.span(),
                value,
                &mut controls.settings,
                &mut problems,
            );
        }
    }
    problems.sort_by_key(|problem| problem.span.as_ref().map_or(0, |span| span.start));
    (controls, problems)
}

/// Reads the setting `key` of `[controls]` into `settings`.
fn read_setting(
    key: &str,
    span: Range<usize>,
    value: &Spanned<DeValue<'_>>,
    settings: &mut Settings,
    problems: &mut Vec<Problem>,
) {
    let choice = |options: &[&str]| -> Result<String, Problem> {
        let text = value.get_ref().as_str().ok_or_else(|| {
            Problem::at(
                value.span(),
                format!("{key} is one of {}", options.join(", ")),
            )
        })?;
        if options.contains(&text) {
            Ok(text.to_owned())
        } else {
            Err(Problem::at(
                value.span(),
                format!("{key} is one of {}, not \"{text}\"", options.join(", ")),
            ))
        }
    };
    let read = match key {
        "prompts" => choice(&["auto", "keyboard", "controller", "playstation"]).map(|text| {
            settings.prompts = match text.as_str() {
                "keyboard" => Prompts::Keyboard,
                "controller" => Prompts::Controller,
                "playstation" => Prompts::PlayStation,
                _ => Prompts::Auto,
            };
        }),
        "menu_cursor" => choice(&["hidden", "free"]).map(|text| {
            settings.menu_cursor = if text == "free" {
                MenuCursor::Free
            } else {
                MenuCursor::Hidden
            };
        }),
        "view_button" => choice(&["camera", "map"]).map(|text| {
            settings.view_button = if text == "map" {
                ViewButton::Map
            } else {
                ViewButton::Camera
            };
        }),
        "layout" => choice(&["standard", "experimental", "experimental-left"]).map(|text| {
            let layout = Layout::named(&text).unwrap_or_default();
            settings.layout = layout;
            settings.vehicle_layout = layout;
        }),
        "aim" => choice(&["hold", "toggle"]).map(|text| {
            settings.aim = if text == "toggle" {
                Aim::Toggle
            } else {
                Aim::Hold
            };
        }),
        "hold_time" => number(key, value, 0.25..=2.0).map(|seconds| settings.hold_time = seconds),
        "walk_scale" => number(key, value, 0.1..=1.0).map(|scale| settings.walk_scale = scale),
        "first_person" => switch(key, value).map(|on| settings.first_person = on),
        _ => Err(Problem::at(
            span,
            format!(
                "{key} is not a setting of [controls]; the settings are prompts, menu_cursor, \
                 view_button, layout, aim, hold_time, walk_scale, first_person and the tables \
                 mouse and {}",
                layer_names()
            ),
        )),
    };
    if let Err(problem) = read {
        problems.push(problem);
    }
}

/// The names of the layers, for messages.
fn layer_names() -> String {
    crate::layer::LAYERS
        .iter()
        .map(|layer| layer.name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The number `value` holds for `key`, within `range`.
fn number(
    key: &str,
    value: &Spanned<DeValue<'_>>,
    range: std::ops::RangeInclusive<f32>,
) -> Result<f32, Problem> {
    let parsed = match value.get_ref() {
        DeValue::Float(float) => float.as_str().replace('_', "").parse::<f64>().ok(),
        DeValue::Integer(integer) if integer.radix() == 10 => {
            integer.as_str().replace('_', "").parse::<f64>().ok()
        }
        _ => None,
    };
    #[expect(clippy::cast_possible_truncation, reason = "a setting of a few digits")]
    let parsed = parsed.map(|number| number as f32);
    parsed
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            Problem::at(
                value.span(),
                format!(
                    "{key} is a number from {} to {}",
                    range.start(),
                    range.end()
                ),
            )
        })
}

/// The switch `value` holds for `key`.
fn switch(key: &str, value: &Spanned<DeValue<'_>>) -> Result<bool, Problem> {
    value
        .get_ref()
        .as_bool()
        .ok_or_else(|| Problem::at(value.span(), format!("{key} is true or false")))
}

/// What the mouse moves, as `value` says for `key`.
fn mouse_in(key: &str, value: &Spanned<DeValue<'_>>) -> Result<MouseIn, Problem> {
    match value.get_ref().as_str() {
        Some("camera") => Ok(MouseIn::Camera),
        Some("stick") => Ok(MouseIn::Stick),
        _ => Err(Problem::at(
            value.span(),
            format!("{key} is one of camera, stick"),
        )),
    }
}

/// Reads `[controls.mouse]` into `mouse`.
fn read_mouse(value: &Spanned<DeValue<'_>>, mouse: &mut Mouse, problems: &mut Vec<Problem>) {
    let Some(table) = value.get_ref().as_table() else {
        problems.push(Problem::at(value.span(), "mouse is a table"));
        return;
    };
    for (name, value) in table {
        let key = name.get_ref().as_ref();
        let read = match key {
            "sensitivity" => number(key, value, 0.05..=100.0).map(|n| mouse.sensitivity = n),
            "aiming" => number(key, value, 0.05..=20.0).map(|n| mouse.aiming = n),
            "vehicles" => number(key, value, 0.05..=20.0).map(|n| mouse.vehicles = n),
            "wheel_cursor" => number(key, value, 0.05..=20.0).map(|n| mouse.wheel_cursor = n),
            "recentre_after" => number(key, value, 0.0..=30.0).map(|n| mouse.recentre_after = n),
            "invert_y" => switch(key, value).map(|on| mouse.invert_y = on),
            "zoom_slows" => switch(key, value).map(|on| mouse.zoom_slows = on),
            "flight" => mouse_in(key, value).map(|moves| mouse.flight = moves),
            "steering" => mouse_in(key, value).map(|moves| mouse.steering = moves),
            "unarmed_click" => match value.get_ref().as_str() {
                Some("melee") => {
                    mouse.unarmed_click = UnarmedClick::Melee;
                    Ok(())
                }
                Some("attack") => {
                    mouse.unarmed_click = UnarmedClick::Attack;
                    Ok(())
                }
                _ => Err(Problem::at(
                    value.span(),
                    "unarmed_click is one of melee, attack",
                )),
            },
            "recentre" => match value.get_ref().as_str() {
                Some("never") => {
                    mouse.recentre = Recentre::Never;
                    Ok(())
                }
                Some("after_idle") => {
                    mouse.recentre = Recentre::AfterIdle;
                    Ok(())
                }
                Some("always") => {
                    mouse.recentre = Recentre::Always;
                    Ok(())
                }
                _ => Err(Problem::at(
                    value.span(),
                    "recentre is one of never, after_idle, always",
                )),
            },
            _ => Err(Problem::at(
                name.span(),
                format!(
                    "{key} is not a setting of [controls.mouse]; the settings are \
                     sensitivity, aiming, vehicles, invert_y, zoom_slows, recentre, \
                     recentre_after, wheel_cursor, flight, steering and unarmed_click"
                ),
            )),
        };
        if let Err(problem) = read {
            problems.push(problem);
        }
    }
}

/// Reads the table of `layer`'s changed keys into `changes`.
fn read_layer(
    layer: Layer,
    value: &Spanned<DeValue<'_>>,
    changes: &mut Vec<Change>,
    problems: &mut Vec<Problem>,
) {
    let Some(table) = value.get_ref().as_table() else {
        problems.push(Problem::at(
            value.span(),
            format!("{} is a table of actions and their keys", layer.name()),
        ));
        return;
    };
    for (name, keys) in table {
        let Some(list) = keys.get_ref().as_array() else {
            problems.push(Problem::at(
                keys.span(),
                format!(
                    "the keys of {} are a list, such as [\"Space\"]; [] unbinds it",
                    name.get_ref()
                ),
            ));
            continue;
        };
        let mut change = Change {
            layer,
            action: name.get_ref().to_string(),
            span: name.span(),
            keys: Vec::with_capacity(list.len()),
        };
        for item in &**list {
            let Some(text) = item.get_ref().as_str() else {
                problems.push(Problem::at(
                    item.span(),
                    "a key is a name in quotes, such as \"Space\"",
                ));
                continue;
            };
            match Key::named(text) {
                Some(key) if change.keys.iter().any(|(known, _)| *known == key) => {
                    problems.push(Problem::at(
                        item.span(),
                        format!("\"{text}\" is listed twice"),
                    ));
                }
                Some(key) => change.keys.push((key, item.span())),
                None => problems.push(Problem::at(
                    item.span(),
                    format!(
                        "\"{text}\" is not a key Ravana knows{}",
                        suggestion_key(text)
                    ),
                )),
            }
        }
        if change.keys.len() > KEYS_PER_ACTION {
            problems.push(Problem::at(
                keys.span(),
                format!("an action takes at most {KEYS_PER_ACTION} keys"),
            ));
        }
        changes.push(change);
    }
}

/// A hint at the key name closest to `text`, if one is close.
fn suggestion_key(text: &str) -> String {
    let names: Vec<&str> = Key::all().map(Key::name).collect();
    closest(text, &names).map_or_else(String::new, |name| format!(" (did you mean \"{name}\"?)"))
}

/// The one of `names` closest to `text` by edits, when within two.
pub(crate) fn closest<'a>(text: &str, names: &[&'a str]) -> Option<&'a str> {
    let text = text.to_ascii_lowercase();
    names
        .iter()
        .map(|name| (distance(&text, &name.to_ascii_lowercase()), *name))
        .filter(|(edits, _)| *edits <= 2)
        .min_by_key(|(edits, _)| *edits)
        .map(|(_, name)| name)
}

/// The edits that turn `a` into `b`: letters inserted, removed or
/// changed.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, left) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, right) in b.iter().enumerate() {
            let substituted = previous + usize::from(left != *right);
            previous = row[j + 1];
            row[j + 1] = substituted.min(row[j] + 1).min(previous + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::{Aim, MouseIn, Problem, Prompts, Recentre, UnarmedClick, closest, parse};
    use crate::key::Key;
    use crate::layer::{Layer, ViewButton};
    use crate::layout::Layout;

    /// Settings and changed keys are read, with where each key is named.
    #[test]
    fn reads_settings_and_keys() {
        let text = "[paths]\ngame_dir = 'x'\n[controls]\nprompts = \"keyboard\"\nview_button = \"map\"\n\
                    layout = \"experimental\"\naim = \"toggle\"\nhold_time = 0.75\n\
                    [controls.mouse]\nsensitivity = 2\ninvert_y = true\nrecentre = \"never\"\n\
                    [controls.on_foot]\njump = [\"C\", \"Mouse4\"]\nmelee = []\n";
        let (controls, problems) = parse(text);
        assert_eq!(problems, Vec::new());
        let settings = controls.settings;
        assert_eq!(settings.prompts, Prompts::Keyboard);
        assert_eq!(settings.view_button, ViewButton::Map);
        assert_eq!(settings.layout, Layout::Experimental);
        assert_eq!(settings.aim, Aim::Toggle);
        assert!((settings.hold_time - 0.75).abs() < 1e-6);
        let (walking, problems) = parse("[controls]\nwalk_scale = 0.6\nfirst_person = true\n");
        assert_eq!(problems, Vec::new());
        assert!((walking.settings.walk_scale - 0.6).abs() < 1e-6);
        assert!(walking.settings.first_person);
        assert!(!super::Settings::default().first_person);
        let (pinned, problems) = parse("[controls]\nprompts = \"playstation\"\n");
        assert_eq!(problems, Vec::new());
        assert_eq!(pinned.settings.prompts, Prompts::PlayStation);
        let (flying, problems) =
            parse("[controls.mouse]\nflight = \"stick\"\nsteering = \"camera\"\n");
        assert_eq!(problems, Vec::new());
        assert_eq!(flying.settings.mouse.flight, MouseIn::Stick);
        assert_eq!(flying.settings.mouse.steering, MouseIn::Camera);
        assert_eq!(super::Mouse::default().flight, MouseIn::Camera);
        assert_eq!(super::Mouse::default().unarmed_click, UnarmedClick::Melee);
        let (attacking, problems) = parse("[controls.mouse]\nunarmed_click = \"attack\"\n");
        assert_eq!(problems, Vec::new());
        assert_eq!(attacking.settings.mouse.unarmed_click, UnarmedClick::Attack);
        let (_, problems) = parse("[controls.mouse]\nsteering = \"wheel\"\n");
        assert_eq!(problems.len(), 1);
        assert!((super::Settings::default().walk_scale - 0.4).abs() < 1e-6);
        assert!((settings.mouse.sensitivity - 2.0).abs() < 1e-6);
        assert!(settings.mouse.invert_y);
        assert_eq!(settings.mouse.recentre, Recentre::Never);
        assert_eq!(controls.changes.len(), 2);
        let jump = &controls.changes[0];
        assert_eq!((jump.layer, jump.action.as_str()), (Layer::OnFoot, "jump"));
        assert_eq!(jump.keys[0].0, Key::named("C").unwrap());
        assert_eq!(&text[jump.keys[1].1.clone()], "\"Mouse4\"");
        assert_eq!(controls.changes[1].keys, Vec::new());
    }

    /// Mistakes are reported with their line and column, and suggest the
    /// name meant; a mistake nowhere in particular has no place.
    #[test]
    fn reports_mistakes() {
        let text = "[controls]\nprompts = \"keys\"\nwobble = 1\n[controls.mouse]\nsensitivity = \"high\"\n\
                    [controls.driving]\nhandbrake = [\"Spcae\", \"Space\", \"Space\"]\n";
        let (_, problems) = parse(text);
        let described: Vec<String> = problems
            .iter()
            .map(|problem| problem.describe(text))
            .collect();
        assert_eq!(described.len(), 5, "{described:#?}");
        assert!(described[0].starts_with("line 2, column 11: prompts is one of"));
        assert!(described[1].starts_with("line 3, column 1: wobble is not a setting"));
        assert!(described[2].starts_with("line 5, column 15: sensitivity is a number"));
        assert!(described[3].contains("did you mean \"Space\"?"));
        assert!(described[4].contains("\"Space\" is listed twice"));
        assert_eq!(problems[0].place(text), Some((2, 11)));
        assert_eq!(problems[4].place(text), Some((7, 32)));
        assert!(described.iter().all(|text| !text.contains('`')));
        let nowhere = Problem {
            message: String::from("Esc always does back in menu"),
            span: None,
        };
        assert_eq!(nowhere.place(text), None);
        assert_eq!(nowhere.describe(text), "Esc always does back in menu");
    }

    /// A file that does not parse is one mistake; one without [controls]
    /// none.
    #[test]
    fn broken_and_empty_files() {
        let (_, problems) = parse("[controls\n");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].describe("[controls\n").starts_with("line 1"));
        assert_eq!(parse("[game]\nconsole = 'series-x'\n").1, Vec::new());
    }

    /// The closest name is found within two edits, and only then.
    #[test]
    fn suggests_names() {
        assert_eq!(
            closest("handbrak", &["handbrake", "horn"]),
            Some("handbrake")
        );
        assert_eq!(closest("Spcae", &["Space", "Tab"]), Some("Space"));
        assert_eq!(closest("wobble", &["handbrake", "horn"]), None);
    }
}
