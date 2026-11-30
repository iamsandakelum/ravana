//! The game's icon movie with pictures of keys added. The movie is known
//! by its structure alone: a class table naming sprites
//! `<package>.Main_Button_<number>` for most of the game's icon numbers,
//! the face buttons among them. Every original tag stays byte for byte;
//! each picture is added as a shape and a sprite placing it, exported and
//! classed as `<package>.Main_Button_<number>` with its catalogue number,
//! and a script block of their own declares those classes the way the
//! game's own are declared.

use ravana_formats::gfx::{self, Additions, GfxError, Movie, abc};
use ravana_input::icon::ICONS;

use crate::catalogue::{Catalogue, FIRST};

/// A movie naming fewer of the game's icons than this is not the icon
/// movie.
const FEWEST_ICONS: usize = 20;

/// The face buttons' icons, which the icon movie always has.
const FACE_BUTTONS: [i32; 4] = [30, 31, 32, 33];

/// The class names' stem before the icon number.
const STEM: &str = "Main_Button_";

/// The classes the game's button classes stand on, `Object` first.
const CHAIN: [abc::Name<'static>; 7] = [
    ("", "Object"),
    ("flash.events", "EventDispatcher"),
    ("flash.display", "DisplayObject"),
    ("flash.display", "InteractiveObject"),
    ("flash.display", "DisplayObjectContainer"),
    ("flash.display", "Sprite"),
    ("mx.core", "SpriteAsset"),
];

/// The name of the script block added.
const SCRIPT: &str = "ravana";

/// Why a movie was not spliced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// It is not the icon movie.
    NotIcons,
    /// It is the icon movie with pictures added already.
    Spliced,
    /// It is the icon movie, but it cannot be read or written.
    Unwritable(GfxError),
    /// There is nothing to add.
    Empty,
}

/// The icon number a class name ends in, after [`STEM`], and the package
/// before it.
fn icon_number(name: &[u8]) -> Option<(i32, &str)> {
    let name = std::str::from_utf8(name).ok()?;
    let at = name.rfind(STEM)?;
    let digits = name.get(at + STEM.len()..)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let package = name.get(..at)?.strip_suffix('.')?;
    Some((digits.parse().ok()?, package))
}

/// The package of the icon classes, when `movie` is the icon movie.
fn package<'a>(movie: &Movie<'a>) -> Result<&'a str, Refusal> {
    let classes = movie.classes().map_err(|_| Refusal::NotIcons)?;
    let mut known = Vec::new();
    let mut package = None;
    for (_, name) in classes {
        let Some((number, found)) = icon_number(name) else {
            continue;
        };
        if number >= FIRST {
            return Err(Refusal::Spliced);
        }
        if !ICONS.contains(&number) || package.is_some_and(|known| known != found) {
            continue;
        }
        package = Some(found);
        if !known.contains(&number) {
            known.push(number);
        }
    }
    let faces = FACE_BUTTONS.iter().all(|face| known.contains(face));
    match package {
        Some(package) if faces && known.len() >= FEWEST_ICONS => Ok(package),
        _ => Err(Refusal::NotIcons),
    }
}

/// `bytes` with every picture of `catalogue` added.
///
/// # Errors
///
/// Returns why nothing was added: the bytes are not the icon movie, it
/// holds pictures already, it cannot be written, or there is nothing to
/// add.
pub fn splice(bytes: &[u8], catalogue: &Catalogue) -> Result<Vec<u8>, Refusal> {
    let movie = Movie::parse(bytes).map_err(|_| Refusal::NotIcons)?;
    let package = package(&movie)?;
    if catalogue.is_empty() {
        return Err(Refusal::Empty);
    }
    let mut next = movie.last_id().checked_add(1).ok_or(Refusal::Empty)?;
    let mut definitions = Vec::with_capacity(catalogue.len() * 2048);
    let mut names = Vec::with_capacity(catalogue.len());
    let mut classes = Vec::with_capacity(catalogue.len());
    for (number, _, ink) in catalogue.entries() {
        let (shape, sprite) = (next, next.checked_add(1).ok_or(Refusal::Empty)?);
        next = sprite.checked_add(1).ok_or(Refusal::Empty)?;
        let body = gfx::shape(shape, &ink.fills()).map_err(Refusal::Unwritable)?;
        definitions.extend(gfx::shape_tag(&body).map_err(Refusal::Unwritable)?);
        definitions.extend(gfx::sprite_tag(sprite, shape));
        names.push((sprite, format!("{package}.{STEM}{number}")));
        classes.push(format!("{STEM}{number}"));
    }
    let qualified: Vec<abc::Name<'_>> = classes
        .iter()
        .map(|class| (package, class.as_str()))
        .collect();
    let script = abc::classes(&qualified, &CHAIN);
    let additions = Additions {
        definitions: &definitions,
        names: &names,
        script: &script,
        script_name: SCRIPT,
    };
    movie
        .with_additions(&additions)
        .map_err(Refusal::Unwritable)
}

#[cfg(test)]
mod tests;
