//! The game's icon movie with its pad pictures redrawn as keys. The movie
//! is known by its structure alone: a class table naming sprites
//! `…Main_Button_<number>` for most of the game's icon numbers, the face
//! buttons among them, each sprite one still frame of shapes no other
//! sprite uses. Each icon a picture is drawn for has its back shape
//! replaced by that picture and its other shapes emptied; every other
//! byte of the movie stays as it was.

use std::collections::{BTreeMap, HashMap};

use ravana_formats::gfx::{self, Change, GfxError, Movie, ShapeBody, Sprite};
use ravana_input::icon::ICONS;

use crate::art::Ink;

/// A movie naming fewer of the game's icons than this is not the icon
/// movie.
const FEWEST_ICONS: usize = 20;

/// The face buttons' icons, which the icon movie always has.
const FACE_BUTTONS: [i32; 4] = [30, 31, 32, 33];

/// Why a movie was not redrawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It is not the icon movie.
    NotIcons,
    /// It is the icon movie, but part of it cannot be read.
    Unreadable(GfxError),
    /// It is the icon movie, but no icon of it could be drawn.
    NothingDrawn,
}

/// A redrawn movie and how many of its icons were drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redrawn {
    /// The movie.
    pub bytes: Vec<u8>,
    /// The icons drawn.
    pub icons: usize,
}

/// The icon number a class name ends in, after `Main_Button_`.
fn icon_number(name: &[u8]) -> Option<i32> {
    const MARK: &[u8] = b"Main_Button_";
    let at = name
        .windows(MARK.len())
        .rposition(|window| window == MARK)?;
    let digits = name.get(at + MARK.len()..)?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// The shapes `sprite` places, back to front, when it is one still frame
/// of plain placements at distinct depths.
fn still_shapes(sprite: &Sprite) -> Option<Vec<u16>> {
    let mut placed = Vec::with_capacity(sprite.placements.len());
    for placement in &sprite.placements {
        let Change::Place(character) = placement.change else {
            return None;
        };
        if placement.frame != 0 {
            return None;
        }
        placed.push((placement.depth, character));
    }
    placed.sort_unstable();
    if placed.is_empty() || placed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    Some(placed.into_iter().map(|(_, character)| character).collect())
}

/// How often each character is placed anywhere in `movie`.
fn uses(movie: &Movie<'_>, sprites: &[Sprite]) -> Result<HashMap<u16, usize>, Refusal> {
    let timeline = movie.timeline().map_err(Refusal::Unreadable)?;
    let mut uses = HashMap::new();
    for placement in sprites
        .iter()
        .flat_map(|sprite| &sprite.placements)
        .chain(&timeline)
    {
        match placement.change {
            Change::Place(character) | Change::Mask(character) | Change::Replace(character) => {
                *uses.entry(character).or_insert(0) += 1;
            }
            Change::Modify | Change::Remove => {}
            Change::Unread => return Err(Refusal::Unreadable(GfxError::Truncated)),
        }
    }
    Ok(uses)
}

/// The icon movie's sprites by icon number, when `movie` is it.
fn icons(movie: &Movie<'_>) -> Result<BTreeMap<i32, u16>, Refusal> {
    let classes = movie.classes().map_err(|_| Refusal::NotIcons)?;
    let mut found = BTreeMap::new();
    for (sprite, name) in classes {
        if let Some(number) = icon_number(name).filter(|number| ICONS.contains(number)) {
            found.entry(number).or_insert(sprite);
        }
    }
    let faces = FACE_BUTTONS.iter().all(|face| found.contains_key(face));
    if found.len() < FEWEST_ICONS || !faces {
        return Err(Refusal::NotIcons);
    }
    Ok(found)
}

/// `bytes` with each icon `draw` gives a picture for redrawn as it.
///
/// # Errors
///
/// Returns why nothing was drawn: the bytes are not the icon movie, part
/// of it cannot be read, or no icon could be drawn.
pub fn redraw(bytes: &[u8], draw: &dyn Fn(i32) -> Option<Ink>) -> Result<Redrawn, Refusal> {
    let movie = Movie::parse(bytes).map_err(|_| Refusal::NotIcons)?;
    let icons = icons(&movie)?;
    if movie.has_buttons() {
        return Err(Refusal::Unreadable(GfxError::Truncated));
    }
    let sprites = movie.sprites().map_err(Refusal::Unreadable)?;
    let uses = uses(&movie, &sprites)?;
    let defined = movie.shape_counts();
    let by_id: HashMap<u16, &Sprite> = sprites.iter().map(|sprite| (sprite.id, sprite)).collect();
    let mut bodies: Vec<ShapeBody> = Vec::new();
    let mut drawn = 0;
    for (number, sprite) in icons {
        let Some(shapes) = by_id.get(&sprite).and_then(|sprite| still_shapes(sprite)) else {
            continue;
        };
        let own = shapes
            .iter()
            .all(|shape| uses.get(shape) == Some(&1) && defined.get(shape) == Some(&1));
        if !own {
            continue;
        }
        let Some(ink) = draw(number) else {
            continue;
        };
        let Some((&back, rest)) = shapes.split_first() else {
            continue;
        };
        bodies.push(gfx::shape(back, &ink.fills()).map_err(Refusal::Unreadable)?);
        for &shape in rest {
            bodies.push(gfx::shape(shape, &[]).map_err(Refusal::Unreadable)?);
        }
        drawn += 1;
    }
    if drawn == 0 {
        return Err(Refusal::NothingDrawn);
    }
    let bytes = movie.with_shapes(&bodies).map_err(Refusal::Unreadable)?;
    Ok(Redrawn {
        bytes,
        icons: drawn,
    })
}

#[cfg(test)]
mod tests;
