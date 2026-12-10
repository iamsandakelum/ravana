//! Which picture each prompt shows. While the keyboard and mouse are in
//! use and the game holds the icon movie with keys added, an icon number
//! the game draws is swapped for the number of a picture of keys: when the
//! game says which of its inputs the prompt is for and prompts know it,
//! the key of that input's action, in the action's own situation; else the
//! key bound to the icon's button in the situation in effect. While a
//! PlayStation pad is in use, an icon the pad shows its own way is swapped
//! for the pad's picture. Otherwise the number is kept, and the game draws
//! its own. Reading is lock-free and allocates nothing; a new binding table
//! is answered with a new remap, built once by whichever game thread first
//! sees it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use ravana_input::bindings;
use ravana_input::context;
use ravana_input::device::{self, Device};
use ravana_input::hint;
use ravana_input::icon;
use ravana_input::layer::Layer;

use crate::catalogue::{Catalogue, Hints, NUMBERS, Row};

/// A remap built from one binding table.
struct Remap {
    /// The table's generation.
    generation: u64,
    /// One row for each situation.
    rows: Vec<Row>,
    /// The pictures of the game inputs' actions, for each situation.
    hints: Vec<Hints>,
    /// The picture of both sticks' keys, for each situation; 0 where there
    /// is none.
    pairs: Vec<i32>,
}

/// Where a picture shown came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The game's own picture is kept.
    Game,
    /// The key of the game input's action in the situation given.
    Input(Layer),
    /// The key bound to the icon's button in the situation in effect.
    Button,
    /// A PlayStation pad's picture of the icon.
    PlayStation,
}

/// The picture a prompt's icon shows, and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// The number of the picture drawn: the game's own icon number when
    /// it is kept.
    pub number: i32,
    /// Where it came from.
    pub how: How,
}

/// The pictures the movie the game holds was spliced with.
static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();

/// A PlayStation pad's pictures among them, by the game's icon number; 0
/// where the game's own is kept.
static PLAYSTATION: OnceLock<Row> = OnceLock::new();

/// The remap in effect; remaps are kept for as long as the game runs, as
/// a game thread may still read one.
static ACTIVE: AtomicPtr<Remap> = AtomicPtr::new(std::ptr::null_mut());

/// Held while a remap is built.
static BUILDING: AtomicBool = AtomicBool::new(false);

/// Whether every load of the icon movie so far was answered with keys
/// added.
static SERVED: AtomicBool = AtomicBool::new(false);

/// Keeps `catalogue` as the pictures icons are swapped for; the first one
/// kept stays.
pub fn keep(catalogue: Catalogue) {
    let _ = PLAYSTATION.set(catalogue.playstation());
    let _ = CATALOGUE.set(catalogue);
}

/// Says whether the game holds the icon movie with keys added in every
/// place it loaded it.
pub fn served(all: bool) {
    SERVED.store(all, Ordering::Release);
}

/// Builds and publishes the remap for the binding table in effect, unless
/// another thread is building one.
fn rebuild(generation: u64) {
    let Some(catalogue) = CATALOGUE.get() else {
        return;
    };
    if BUILDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let table = bindings::current();
    let remap = Remap {
        generation,
        rows: catalogue.remap(table),
        hints: catalogue.hints(table),
        pairs: catalogue.pairs(table),
    };
    ACTIVE.store(Box::into_raw(Box::new(remap)), Ordering::Release);
    BUILDING.store(false, Ordering::Release);
}

/// The remap for the binding table in effect, built first when there is
/// none yet; `None` while it cannot be had.
fn active() -> Option<&'static Remap> {
    let generation = bindings::current().generation();
    let mut active = ACTIVE.load(Ordering::Acquire);
    if active.is_null() || unsafe { (*active).generation } != generation {
        rebuild(generation);
        active = ACTIVE.load(Ordering::Acquire);
        if active.is_null() || unsafe { (*active).generation } != generation {
            return None;
        }
    }
    Some(unsafe { &*active })
}

/// The keys the picture of `number` shows, in words, for the log; `None`
/// for a number the pictures do not hold.
#[must_use]
pub(crate) fn keys_of(number: i32) -> Option<String> {
    let picture = CATALOGUE.get()?.picture(number)?;
    let names: Vec<&str> = picture.keys.iter().map(|key| key.name()).collect();
    Some(names.join("+"))
}

/// The icon numbers of the left stick and the right stick pressed.
const STICK_PRESSES: (i32, i32) = (16, 25);

/// The pictures to draw for a prompt whose icons are `icons`, each swapped
/// for its picture of `pictures`, for the game's input named by the hash
/// `input`: when the input is not one prompts know and the game draws
/// both sticks pressed, the two keys for them as one picture, the keys
/// held together, in the first's place, the second left out; else the
/// pictures as they are.
#[must_use]
pub(crate) fn joined(icons: &[i32], pictures: &[i32], input: Option<u32>) -> Vec<i32> {
    let mut drawn = pictures.to_vec();
    let unknown = input.is_some_and(|hash| hint::named(hash).is_none());
    let at = |number: i32| icons.iter().position(|icon| *icon == number);
    let (Some(left), Some(right)) = (at(STICK_PRESSES.0), at(STICK_PRESSES.1)) else {
        return drawn;
    };
    let swapped = |place: usize| pictures.get(place) != icons.get(place);
    if !unknown || !swapped(left) || !swapped(right) {
        return drawn;
    }
    let Some(pair) = active()
        .and_then(|remap| remap.pairs.get(context::stack_index()).copied())
        .filter(|&pair| pair != 0)
    else {
        return drawn;
    };
    drawn[left.min(right)] = pair;
    drawn.remove(left.max(right));
    drawn
}

/// Tells input the pad button the game draws a prompt for the game's input
/// named by the hash `input` on, as its own icon `number`, so the keys
/// follow the game's controller layout; nothing for a prompt of no input
/// or an icon of more than one control.
pub(crate) fn tell_layout(number: i32, input: Option<u32>) {
    if let Some(hash) = input
        && let Some(&[control]) = icon::controls(number)
    {
        ravana_input::drawn(hash, control);
    }
}

/// The picture to draw for the game's icon `number` of a prompt for the
/// game's input named by the hash `input`, when the game says: while the
/// keyboard and mouse are in use, the picture of its keys; while a
/// PlayStation pad is, the pad's picture of the icon; else, or when there
/// is none, the game's own.
#[must_use]
pub(crate) fn shown(number: i32, input: Option<u32>) -> Shown {
    let kept = Shown {
        number,
        how: How::Game,
    };
    if !SERVED.load(Ordering::Acquire) {
        return kept;
    }
    let Some(slot) = usize::try_from(number).ok().filter(|&at| at < NUMBERS) else {
        return kept;
    };
    match device::current() {
        Device::Keyboard => keyed(number, slot, input),
        Device::PlayStation => PLAYSTATION
            .get()
            .and_then(|row| row.get(slot))
            .copied()
            .filter(|&picture| picture != 0)
            .map(|picture| Shown {
                number: picture,
                how: How::PlayStation,
            }),
        Device::Controller => None,
    }
    .unwrap_or(kept)
}

/// The picture of keys for the game's icon `number`, at `slot` of a remap
/// row, of a prompt for the game's input named by the hash `input`: its
/// action's key when the action presses the icon's one button, else the
/// key bound to the button in the situation in effect; `None` when the
/// keys have no picture there.
fn keyed(number: i32, slot: usize, input: Option<u32>) -> Option<Shown> {
    let remap = active()?;
    let stack = context::stack_index();
    if let Some(found) = input.and_then(hint::position)
        && let Some(&[control]) = icon::controls(number)
        && let Some(choice) = remap
            .hints
            .get(stack)
            .and_then(|hints| hints.get(found))
            .and_then(|choices| {
                choices
                    .iter()
                    .flatten()
                    .find(|choice| choice.control == control)
            })
    {
        return Some(Shown {
            number: choice.picture,
            how: How::Input(choice.layer),
        });
    }
    remap
        .rows
        .get(stack)
        .and_then(|row| row.get(slot))
        .copied()
        .filter(|&picture| picture != 0)
        .map(|picture| Shown {
            number: picture,
            how: How::Button,
        })
}

#[cfg(test)]
mod tests {
    use super::{How, Shown, joined, keep, keys_of, served, shown};
    use crate::art::{self, Picture};
    use crate::catalogue::Catalogue;
    use crate::layout::tests::Squares;
    use ravana_input::bindings;
    use ravana_input::context::{self, Context};
    use ravana_input::device::{self, Device};
    use ravana_input::key::Key;
    use ravana_input::layer::{Layer, Stack};
    use ravana_title::sites::name_hash;

    /// While the keyboard and mouse are in use a prompt of a game input
    /// prompts know shows its action's key in the action's own situation,
    /// wherever the keys are; one of no input, or one the game draws on
    /// another button, shows the key of its button where the keys are; a
    /// number not a pad icon, and every prompt while a controller is in
    /// use, keep the game's own picture. At the wheel an input prompts do
    /// not know drawn on both sticks pressed shows one picture of E and C
    /// held together, where a known input's two pictures stay apart. While
    /// a PlayStation pad is in use A shows the pad's cross, and a stick's
    /// directions keep the game's picture.
    #[test]
    fn shows_by_input_then_by_button() {
        let catalogue =
            Catalogue::new(bindings::current(), &|picture| art::draw(&Squares, picture));
        let number = |name: &str| {
            let picture = Picture::of(30, &[Key::named(name).unwrap()]).unwrap();
            catalogue.number(&picture).unwrap()
        };
        let (f, tab, space, enter) = (number("F"), number("Tab"), number("Space"), number("Enter"));
        let cross = catalogue.number(&Picture::playstation(30)).unwrap();
        keep(catalogue);
        served(true);
        device::publish(Device::Keyboard, 1);
        let at = |stack| {
            context::publish(
                Context {
                    stack,
                    soft_menu: false,
                },
                1,
            );
        };
        let entering = Some(name_hash("INPUT_ENTER"));
        let handbrake = Some(name_hash("INPUT_VEH_HANDBRAKE"));
        at(Stack::Base(Layer::OnFoot, None));
        assert_eq!(
            shown(33, None),
            Shown {
                number: f,
                how: How::Button
            }
        );
        assert_eq!(
            shown(33, entering),
            Shown {
                number: f,
                how: How::Input(Layer::OnFoot)
            }
        );
        at(Stack::Exclusive(Layer::Menu));
        assert_eq!(shown(33, None).number, tab);
        assert_eq!(
            shown(33, entering),
            Shown {
                number: f,
                how: How::Input(Layer::OnFoot)
            }
        );
        assert_eq!(
            shown(30, handbrake),
            Shown {
                number: space,
                how: How::Input(Layer::Driving)
            }
        );
        assert_eq!(
            shown(30, Some(name_hash("INPUT_SPRINT"))),
            Shown {
                number: enter,
                how: How::Button
            }
        );
        assert_eq!(shown(5_000, entering).how, How::Game);
        assert_eq!(keys_of(f).as_deref(), Some("F"));
        at(Stack::Base(Layer::Driving, None));
        let both = |input: Option<u32>| {
            let pictures = [shown(16, input).number, shown(25, input).number];
            (pictures, joined(&[16, 25], &pictures, input))
        };
        let (pictures, drawn) = both(Some(name_hash("INPUT_LOOK_FOR_A_TARGET")));
        assert_eq!(drawn.len(), 1);
        assert_eq!(keys_of(drawn[0]).as_deref(), Some("E+C"));
        assert_eq!(keys_of(pictures[0]).as_deref(), Some("E"));
        assert_eq!(keys_of(pictures[1]).as_deref(), Some("C"));
        let (pictures, drawn) = both(Some(name_hash("INPUT_VEH_HORN")));
        assert_eq!(drawn, pictures);
        assert_eq!(joined(&[16, 25], &[16, 25], Some(5)), [16, 25]);
        device::publish(Device::Controller, 2);
        assert_eq!(
            shown(33, entering),
            Shown {
                number: 33,
                how: How::Game
            }
        );
        device::publish(Device::PlayStation, 3);
        assert_eq!(
            shown(30, entering),
            Shown {
                number: cross,
                how: How::PlayStation
            }
        );
        assert_eq!(shown(17, None).how, How::Game);
    }
}
