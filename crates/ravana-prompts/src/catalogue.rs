//! Every picture prompts may need, numbered after the game's own icons:
//! first a PlayStation pad's pictures of the icons it shows its own way,
//! whose numbers no binding moves; then for the keyboard and mouse one for
//! each set of keys any situation's bindings give any icon, and one for
//! every single key, so that a key rebound while the game runs still has
//! its picture. Numbers start at [`FIRST`], well clear of the game's own,
//! which stop below 60.

use std::collections::HashMap;

use ravana_input::action::{Control, Kind};
use ravana_input::bindings::Table;
use ravana_input::hint::{self, INPUTS, PLACES};
use ravana_input::icon::{self, ICONS};
use ravana_input::key::Key;
use ravana_input::layer::{Layer, Stack};

use crate::art::{Form, Ink, Picture};
use crate::playstation;

/// The number of the first picture.
pub const FIRST: i32 = 1000;

/// Icon numbers a remap row covers: every number the game draws for the
/// pad is below it.
pub const NUMBERS: usize = 64;

/// One row of a remap: for each of the game's icon numbers, the number of
/// the picture shown instead, or 0 to keep the game's.
pub type Row = [i32; NUMBERS];

/// The picture of the key one of a game input's actions shows, with the
/// control the action presses and the situation it is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// The control the action presses.
    pub control: Control,
    /// The picture's number.
    pub picture: i32,
    /// The situation the action is from.
    pub layer: Layer,
}

/// The pictures of a game input's actions in one situation, the likeliest
/// first.
pub type Choices = [Option<Choice>; PLACES];

/// For each input of [`INPUTS`], the pictures of its actions in one
/// situation.
pub type Hints = Vec<Choices>;

/// The pictures drawn, each with its number and ink.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// The pictures and their ink, in number order from [`FIRST`].
    entries: Vec<(Picture, Ink)>,
    /// The number of each picture.
    numbers: HashMap<Picture, i32>,
}

impl Catalogue {
    /// A PlayStation pad's pictures, then the pictures `table` calls for in
    /// every situation, then every single key, each drawn by `draw`; a
    /// picture `draw` cannot draw is left out.
    #[must_use]
    pub fn new(table: &Table, draw: &dyn Fn(&Picture) -> Option<Ink>) -> Self {
        let mut catalogue = Self::default();
        for number in playstation::REDRAWN {
            catalogue.add(Picture::playstation(number), draw);
        }
        for stack in Stack::all() {
            for number in ICONS {
                let picture = icon::keys(table, stack, number, Some(Kind::Tap))
                    .and_then(|keys| Picture::of(number, &keys));
                if let Some(picture) = picture {
                    catalogue.add(picture, draw);
                }
            }
            if let Some(picture) = both_sticks(table, stack) {
                catalogue.add(picture, draw);
            }
        }
        for key in Key::all() {
            let picture = Picture {
                form: Form::Single,
                keys: vec![key],
            };
            catalogue.add(picture, draw);
        }
        catalogue
    }

    /// Adds `picture` drawn by `draw`, when new and drawable.
    fn add(&mut self, picture: Picture, draw: &dyn Fn(&Picture) -> Option<Ink>) {
        if self.numbers.contains_key(&picture) {
            return;
        }
        let Some(ink) = draw(&picture) else {
            return;
        };
        let Ok(offset) = i32::try_from(self.entries.len()) else {
            return;
        };
        self.numbers.insert(picture.clone(), FIRST + offset);
        self.entries.push((picture, ink));
    }

    /// The pictures with their numbers and ink.
    pub fn entries(&self) -> impl Iterator<Item = (i32, &Picture, &Ink)> {
        (FIRST..)
            .zip(&self.entries)
            .map(|(number, (picture, ink))| (number, picture, ink))
    }

    /// How many pictures it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The number of `picture`, when it holds it.
    #[must_use]
    pub fn number(&self, picture: &Picture) -> Option<i32> {
        self.numbers.get(picture).copied()
    }

    /// The picture of `number`, when it holds it.
    #[must_use]
    pub fn picture(&self, number: i32) -> Option<&Picture> {
        let at = usize::try_from(number.checked_sub(FIRST)?).ok()?;
        self.entries.get(at).map(|(picture, _)| picture)
    }

    /// The remap for `table`: for each situation, in the order of
    /// [`Stack::all`], the picture each icon shows; 0 where the keys have
    /// no picture here, so the icon stays the game's.
    #[must_use]
    pub(crate) fn remap(&self, table: &Table) -> Vec<Row> {
        Stack::all()
            .into_iter()
            .map(|stack| {
                let mut row = [0; NUMBERS];
                for number in ICONS {
                    let picture = icon::keys(table, stack, number, Some(Kind::Tap))
                        .and_then(|keys| Picture::of(number, &keys));
                    let found = picture.and_then(|picture| self.number(&picture));
                    let slot = usize::try_from(number).ok().and_then(|at| row.get_mut(at));
                    if let (Some(found), Some(slot)) = (found, slot) {
                        *slot = found;
                    }
                }
                row
            })
            .collect()
    }

    /// A PlayStation pad's pictures: for each of the game's icon numbers,
    /// the number of the pad's picture of it, or 0 where the game's own is
    /// kept.
    #[must_use]
    pub(crate) fn playstation(&self) -> Row {
        let mut row = [0; NUMBERS];
        for number in playstation::REDRAWN {
            let found = self.number(&Picture::playstation(number));
            let slot = usize::try_from(number).ok().and_then(|at| row.get_mut(at));
            if let (Some(found), Some(slot)) = (found, slot) {
                *slot = found;
            }
        }
        row
    }

    /// The number of the picture of both sticks' keys under `table` for
    /// each situation, in the order of [`Stack::all`]: 0 where they have
    /// none.
    #[must_use]
    pub(crate) fn pairs(&self, table: &Table) -> Vec<i32> {
        Stack::all()
            .into_iter()
            .map(|stack| {
                both_sticks(table, stack)
                    .and_then(|picture| self.number(&picture))
                    .unwrap_or(0)
            })
            .collect()
    }

    /// The pictures of the game inputs' actions under `table`: for each
    /// situation, in the order of [`Stack::all`], and each input of
    /// [`INPUTS`], the picture of each action's key, as
    /// [`hint::choices_in`] orders them while the keys follow the situation,
    /// each key one that presses its button there; none where a key has no
    /// picture here.
    #[must_use]
    pub(crate) fn hints(&self, table: &Table) -> Vec<Hints> {
        Stack::all()
            .into_iter()
            .map(|stack| {
                INPUTS
                    .iter()
                    .map(|input| {
                        let mut choices: Choices = [None; PLACES];
                        let found = hint::choices_in(table, input, stack);
                        for (slot, (layer, control, _, key)) in choices.iter_mut().zip(found) {
                            let picture = Picture {
                                form: Form::Single,
                                keys: vec![key],
                            };
                            *slot = self.number(&picture).map(|picture| Choice {
                                control,
                                picture,
                                layer,
                            });
                        }
                        choices
                    })
                    .collect()
            })
            .collect()
    }
}

/// The picture of the keys that press both sticks in `stack`: the one key
/// that presses both at once where one does, as the special ability's;
/// else side by side the left stick's key, then the right's; none when
/// either has no key.
fn both_sticks(table: &Table, stack: Stack) -> Option<Picture> {
    if let Some(key) = table.both_sticks_key(stack) {
        return Some(Picture {
            form: Form::Level,
            keys: vec![key],
        });
    }
    let left = table.keycap(stack, Control::LeftStickPress, Some(Kind::Tap))?;
    let right = table.keycap(stack, Control::RightStickPress, Some(Kind::Tap))?;
    Some(Picture {
        form: Form::Level,
        keys: vec![left, right],
    })
}

#[cfg(test)]
mod tests {
    use super::{Catalogue, FIRST};
    use crate::art::{self, Ink};
    use crate::layout::tests::Squares;
    use crate::playstation;
    use ravana_input::action::Control;
    use ravana_input::bindings::Table;
    use ravana_input::hint;
    use ravana_input::icon::ICONS;
    use ravana_input::key::Key;
    use ravana_input::layer::{Layer, Stack};
    use ravana_input::settings::Controls;
    use ravana_title::sites::name_hash;

    /// Draws with the stand-in font.
    fn draw(picture: &art::Picture) -> Option<Ink> {
        art::draw(&Squares, picture)
    }

    /// Every situation's icons map to pictures held, each picture is held
    /// once, and every single key has one.
    #[test]
    fn holds_every_situation_and_every_key() {
        let table = Table::build(&Controls::default()).unwrap();
        let catalogue = Catalogue::new(&table, &draw);
        assert!(catalogue.len() > Key::all().count());
        let remap = catalogue.remap(&table);
        assert_eq!(remap.len(), Stack::all().len());
        let menu = Stack::Exclusive(Layer::Menu).index();
        for number in ICONS {
            let shown = remap[menu][usize::try_from(number).unwrap()];
            assert!(shown >= FIRST, "menu icon {number}");
        }
        let enter = Key::named("Enter").unwrap();
        let single = art::Picture::of(30, &[enter]).unwrap();
        assert_eq!(remap[menu][30], catalogue.number(&single).unwrap());
        let numbers: Vec<i32> = catalogue.entries().map(|(number, _, _)| number).collect();
        let expected: Vec<i32> = (FIRST..).take(catalogue.len()).collect();
        assert_eq!(numbers, expected);
    }

    /// Each situation holds the pictures of the game inputs' actions: of
    /// the situation's own actions in the world, and of every action's own
    /// situation in menus and the map. Entering a car shows F on foot and in
    /// menus alike, the handbrake Space in menus and nothing on foot, where
    /// its button's key is shown, ducking at the wheel X beside the
    /// headlights' H on the same button, B in the game's own layout.
    #[test]
    fn holds_the_inputs_actions() {
        let table = Table::build(&Controls::default()).unwrap();
        let catalogue = Catalogue::new(&table, &draw);
        let hints = catalogue.hints(&table);
        assert_eq!(hints.len(), Stack::all().len());
        let single = |name: &str| {
            let picture = art::Picture::of(30, &[Key::named(name).unwrap()]).unwrap();
            catalogue.number(&picture).unwrap()
        };
        let choice = |stack: Stack, name: &str| {
            let input = hint::position(name_hash(name)).unwrap();
            hints[stack.index()][input][0]
                .map(|choice| (choice.control, choice.picture, choice.layer))
        };
        let first = |stack: Stack, name: &str| choice(stack, name).unwrap();
        let on_foot = [
            Stack::Base(Layer::OnFoot, None),
            Stack::Base(Layer::OnFoot, Some(Layer::Wheel)),
        ];
        let menus = [Stack::Exclusive(Layer::Menu), Stack::Exclusive(Layer::Map)];
        for stack in on_foot.into_iter().chain(menus) {
            assert_eq!(
                first(stack, "INPUT_ENTER"),
                (Control::Y, single("F"), Layer::OnFoot)
            );
        }
        for stack in menus {
            assert_eq!(
                first(stack, "INPUT_VEH_HANDBRAKE"),
                (Control::A, single("Space"), Layer::Driving)
            );
        }
        for stack in on_foot {
            assert_eq!(choice(stack, "INPUT_VEH_HANDBRAKE"), None);
        }
        let driving = Stack::Base(Layer::Driving, None);
        assert_eq!(
            first(driving, "INPUT_VEH_DUCK"),
            (Control::B, single("X"), Layer::Driving)
        );
        assert_eq!(
            first(driving, "INPUT_VEH_HEADLIGHT"),
            (Control::B, single("H"), Layer::Driving)
        );
        let bicycle = Stack::Base(Layer::Bicycle, None);
        assert_eq!(
            first(bicycle, "INPUT_VEH_EXIT"),
            (Control::Y, single("F"), Layer::Bicycle)
        );
        assert!(
            catalogue
                .hints(&table)
                .iter()
                .all(|situation| situation.len() == hint::INPUTS.len())
        );
    }

    /// A PlayStation pad's pictures come first, one for each icon it draws
    /// its own way, so their numbers do not move with the keys; the icons
    /// it draws as the game does keep the game's.
    #[test]
    fn playstation_pictures_come_first() {
        let table = Table::build(&Controls::default()).unwrap();
        let catalogue = Catalogue::new(&table, &draw);
        let row = catalogue.playstation();
        for (number, expected) in playstation::REDRAWN.into_iter().zip(FIRST..) {
            assert_eq!(row[usize::try_from(number).unwrap()], expected, "{number}");
        }
        assert_eq!(row[17], 0);
        assert_eq!(row[58], 0);
        assert_eq!(
            catalogue.picture(FIRST),
            Some(&art::Picture::playstation(playstation::REDRAWN[0]))
        );
    }

    /// Pictures that cannot be drawn are left out and remap to nothing.
    #[test]
    fn leaves_out_what_cannot_be_drawn() {
        let table = Table::build(&Controls::default()).unwrap();
        let catalogue = Catalogue::new(&table, &|_| None);
        assert!(catalogue.is_empty());
        assert!(
            catalogue
                .remap(&table)
                .iter()
                .all(|row| row.iter().all(|&n| n == 0))
        );
        assert!(catalogue.playstation().iter().all(|&n| n == 0));
    }
}
