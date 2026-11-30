use ravana_formats::gfx::Movie;
use ravana_input::bindings::Table;
use ravana_input::icon::ICONS;
use ravana_input::settings::Controls;

use super::{Refusal, icon_number, splice};
use crate::art;
use crate::catalogue::{Catalogue, FIRST};
use crate::layout::tests::Squares;

/// A tag with a long header.
fn tag(code: u16, body: &[u8]) -> Vec<u8> {
    let head = (code << 6) | 0x3F;
    let length = u32::try_from(body.len()).unwrap();
    [&head.to_le_bytes()[..], &length.to_le_bytes(), body].concat()
}

/// A name table of `code` naming `names`.
fn names(code: u16, names: &[(u16, String)]) -> Vec<u8> {
    let mut body = u16::try_from(names.len()).unwrap().to_le_bytes().to_vec();
    for (id, name) in names {
        body.extend(id.to_le_bytes());
        body.extend(name.bytes());
        body.push(0);
    }
    tag(code, &body)
}

/// An icon movie laid out as the game's: a shape and a sprite for each of
/// `icons`, the export table, one script block, the class table, the end
/// of the frame.
fn movie(icons: &[i32]) -> Vec<u8> {
    let mut bytes = b"GFX\x0a\0\0\0\0\x00\x00\x1e\x01\x00".to_vec();
    let mut named = Vec::new();
    for (index, &number) in icons.iter().enumerate() {
        let index = u16::try_from(index).unwrap();
        let (shape, sprite) = (1 + index * 2, 2 + index * 2);
        bytes.extend(tag(32, &[&shape.to_le_bytes()[..], &[0xAB]].concat()));
        let mut body = [sprite.to_le_bytes(), 0u16.to_le_bytes()].concat();
        body.extend([0x86, 0x06, 0x06, 1, 0, 0, 0, 0]);
        body[6..8].copy_from_slice(&shape.to_le_bytes());
        body.extend([0, 0]);
        bytes.extend(tag(39, &body));
        named.push((sprite, format!("game.icons.Main_Button_{number}")));
    }
    bytes.extend(names(56, &named));
    bytes.extend(tag(82, b"\x01\0\0\0frame1\0ABC"));
    let mut classes = named.clone();
    classes.push((0, "game.icons.Main".to_owned()));
    bytes.extend(names(76, &classes));
    bytes.extend([0x40, 0x00, 0, 0]);
    let length = u32::try_from(bytes.len()).unwrap();
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes
}

/// The catalogue of the default keys, drawn with the stand-in font.
fn catalogue() -> Catalogue {
    let table = Table::build(&Controls::default()).unwrap();
    Catalogue::new(&table, &|picture| art::draw(&Squares, picture))
}

/// The original tags stay in order, byte for byte; the pictures come
/// before the exports, both name tables grow by one name each, and a second
/// script block follows the first.
#[test]
fn adds_every_picture_and_keeps_the_original() {
    let original = movie(&ICONS);
    let catalogue = catalogue();
    let spliced = splice(&original, &catalogue).unwrap();
    let parsed = Movie::parse(&spliced).unwrap();
    let classes = parsed.classes().unwrap();
    assert_eq!(classes.len(), ICONS.len() + 1 + catalogue.len());
    let added: Vec<String> = classes
        .iter()
        .skip(ICONS.len() + 1)
        .map(|(_, name)| String::from_utf8(name.to_vec()).unwrap())
        .collect();
    assert_eq!(added[0], format!("game.icons.Main_Button_{FIRST}"));
    let sprites = parsed.sprites().unwrap();
    assert_eq!(sprites.len(), ICONS.len() + catalogue.len());
    let scripts = spliced
        .windows(b"ravana\0".len())
        .filter(|window| *window == b"ravana\0")
        .count();
    assert_eq!(scripts, 1);
    let frame = spliced
        .windows(b"frame1\0ABC".len())
        .position(|w| w == b"frame1\0ABC")
        .unwrap();
    let ours = spliced
        .windows(b"ravana\0".len())
        .position(|w| w == b"ravana\0")
        .unwrap();
    assert!(ours > frame);
    let first_sprite = original
        .windows(4)
        .position(|w| w == [0xC0 | 0x3F, 0x09, 0, 0]);
    assert_eq!(
        first_sprite.is_some(),
        spliced.windows(4).any(|w| w == [0xFF, 0x09, 0, 0])
    );
    assert_eq!(&spliced[..4], &original[..4]);
    assert_eq!(&spliced[13..40], &original[13..40]);
}

/// A movie spliced already, one with too few icons, and bytes that are no
/// movie are refused.
#[test]
fn refuses_what_it_should() {
    let catalogue = catalogue();
    let spliced = splice(&movie(&ICONS), &catalogue).unwrap();
    assert_eq!(splice(&spliced, &catalogue).unwrap_err(), Refusal::Spliced);
    assert_eq!(
        splice(&movie(&ICONS[..10]), &catalogue).unwrap_err(),
        Refusal::NotIcons
    );
    assert_eq!(
        splice(b"no movie", &catalogue).unwrap_err(),
        Refusal::NotIcons
    );
    let empty = Catalogue::default();
    assert_eq!(splice(&movie(&ICONS), &empty).unwrap_err(), Refusal::Empty);
}

/// Numbers and packages are read from class names.
#[test]
fn reads_icon_numbers() {
    assert_eq!(icon_number(b"a.b.Main_Button_30"), Some((30, "a.b")));
    assert_eq!(icon_number(b"Main_Button_30"), None);
    assert_eq!(icon_number(b"a.Main_Button_"), None);
    assert_eq!(icon_number(b"a.Main_Button_3x"), None);
}

/// Splices the movie at `RAVANA_ICON_MOVIE` with the system font, writing
/// the result beside it, for a look at the real thing.
#[test]
#[ignore = "reads a file outside the tree"]
fn splices_the_real_movie() {
    let Ok(path) = std::env::var("RAVANA_ICON_MOVIE") else {
        return;
    };
    let original = std::fs::read(&path).unwrap();
    let table = Table::build(&Controls::default()).unwrap();
    let font = crate::font::Font::open().unwrap();
    let catalogue = Catalogue::new(&table, &|picture| art::draw(&font, picture));
    let spliced = splice(&original, &catalogue).unwrap();
    std::fs::write(format!("{path}.spliced"), &spliced).unwrap();
}
