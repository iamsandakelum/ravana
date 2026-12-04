//! Every picture the keyboard and mouse may need, numbered after the
//! game's own icons: one for each set of keys any situation's bindings
//! give any icon, then one for every single key, so that a key rebound
//! while the game runs still has its picture. Numbers start at
//! [`FIRST`], well clear of the game's own, which stop below 60.

use std::collections::HashMap;

use ravana_input::action::Kind;
use ravana_input::bindings::Table;
use ravana_input::icon::{self, ICONS};
use ravana_input::key::Key;
use ravana_input::layer::Stack;

use crate::art::{Form, Ink, Picture};

/// The number of the first picture.
pub const FIRST: i32 = 1000;

/// Icon numbers a remap row covers: every number the game draws for the
/// pad is below it.
pub const NUMBERS: usize = 64;

/// One row of a remap: for each of the game's icon numbers, the number of
/// the picture shown instead, or 0 to keep the game's.
pub type Row = [i32; NUMBERS];

/// The pictures drawn, each with its number and ink.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// The pictures and their ink, in number order from [`FIRST`].
    entries: Vec<(Picture, Ink)>,
    /// The number of each picture.
    numbers: HashMap<Picture, i32>,
}

impl Catalogue {
    /// The pictures `table` calls for in every situation, then every single
    /// key, each drawn by `draw`; a picture `draw` cannot draw is left out.
    #[must_use]
    pub fn new(table: &Table, draw: &dyn Fn(&Picture) -> Option<Ink>) -> Self {
        let mut catalogue = Self::default();
        for stack in Stack::all() {
            for number in ICONS {
                let picture = icon::keys(table, stack, number, Some(Kind::Tap))
                    .and_then(|keys| Picture::of(number, &keys));
                if let Some(picture) = picture {
                    catalogue.add(picture, draw);
                }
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
}

#[cfg(test)]
mod tests {
    use super::{Catalogue, FIRST};
    use crate::art::{self, Ink};
    use crate::layout::tests::Squares;
    use ravana_input::bindings::Table;
    use ravana_input::icon::ICONS;
    use ravana_input::key::Key;
    use ravana_input::layer::{Layer, Stack};
    use ravana_input::settings::Controls;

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
    }
}
