use ravana_formats::gfx::Movie;
use ravana_input::icon::ICONS;

use super::{Refusal, icon_number, redraw};
use crate::art::Ink;
use crate::outline::{Outline, Rect, round_rect};

/// A tag with a long header.
fn tag(code: u16, body: &[u8]) -> Vec<u8> {
    let head = (code << 6) | 0x3F;
    let length = u32::try_from(body.len()).unwrap();
    [&head.to_le_bytes()[..], &length.to_le_bytes(), body].concat()
}

/// A placement of `character` at `depth` with an identity matrix.
fn place(depth: u16, character: u16) -> Vec<u8> {
    let mut body = vec![0x06];
    body.extend(depth.to_le_bytes());
    body.extend(character.to_le_bytes());
    body.push(0);
    tag(26, &body)
}

/// A stand-in shape body for `id`.
fn picture(id: u16) -> Vec<u8> {
    [&id.to_le_bytes()[..], &[0xAB, 0xCD]].concat()
}

/// An icon movie: for each of `icons`, two shapes of its own placed by a
/// sprite named for its number; `shared` also placed by every sprite.
fn movie(icons: &[i32], shared: Option<u16>) -> Vec<u8> {
    let mut bytes = b"GFX\x0a\0\0\0\0\x00\x00\x1e\x01\x00".to_vec();
    let mut classes = Vec::new();
    if let Some(shape) = shared {
        bytes.extend(tag(32, &picture(shape)));
    }
    for (index, &number) in icons.iter().enumerate() {
        let index = u16::try_from(index).unwrap();
        let (back, front, sprite) = (100 + index * 2, 101 + index * 2, 1000 + index);
        bytes.extend(tag(32, &picture(back)));
        bytes.extend(tag(32, &picture(front)));
        let mut body = [sprite.to_le_bytes(), 1u16.to_le_bytes()].concat();
        body.extend(place(1, back));
        body.extend(place(2, front));
        if let Some(shape) = shared {
            body.extend(place(3, shape));
        }
        body.extend([0, 0]);
        bytes.extend(tag(39, &body));
        classes.push((sprite, format!("platform.input_icons.Main_Button_{number}")));
    }
    let mut table = u16::try_from(classes.len()).unwrap().to_le_bytes().to_vec();
    for (id, name) in &classes {
        table.extend(id.to_le_bytes());
        table.extend(name.bytes());
        table.push(0);
    }
    bytes.extend(tag(76, &table));
    bytes.extend([0, 0]);
    let length = u32::try_from(bytes.len()).unwrap();
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes
}

/// A white square.
fn white_square() -> Ink {
    let outline: Outline = round_rect(Rect::new(4.0, 4.0, 60.0, 60.0), 0.0);
    Ink {
        black: Vec::new(),
        white: vec![outline],
        grey: Vec::new(),
    }
}

/// A white square for every icon.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands for the drawing function, which may draw nothing"
)]
fn square(_: i32) -> Option<Ink> {
    Some(white_square())
}

/// Every icon's back shape is redrawn and its front emptied; everything
/// else is kept.
#[test]
fn redraws_every_icon() {
    let bytes = movie(&ICONS, None);
    let redrawn = redraw(&bytes, &square).unwrap();
    assert_eq!(redrawn.icons, ICONS.len());
    let parsed = Movie::parse(&redrawn.bytes).unwrap();
    assert_eq!(parsed.shape_counts().len(), ICONS.len() * 2);
    assert_eq!(
        parsed.sprites().unwrap(),
        Movie::parse(&bytes).unwrap().sprites().unwrap()
    );
    assert_eq!(
        parsed.classes().unwrap(),
        Movie::parse(&bytes).unwrap().classes().unwrap()
    );
    assert!(redrawn.bytes.len() > bytes.len());
}

/// Only the icons a picture is drawn for change.
#[test]
fn keeps_icons_without_a_picture() {
    let bytes = movie(&ICONS, None);
    let only_a = |number| (number == 30).then(white_square);
    let redrawn = redraw(&bytes, &only_a).unwrap();
    assert_eq!(redrawn.icons, 1);
    assert_eq!(
        redraw(&bytes, &|_| None).unwrap_err(),
        Refusal::NothingDrawn
    );
}

/// A movie with too few icons, without the face buttons, or that is no
/// movie, is not the icon movie; icons sharing a shape are not drawn.
#[test]
fn refuses_other_movies() {
    let few = movie(&ICONS[..10], None);
    assert_eq!(redraw(&few, &square).unwrap_err(), Refusal::NotIcons);
    let faceless: Vec<i32> = ICONS.iter().copied().filter(|&n| n != 31).collect();
    let faceless = movie(&faceless, None);
    assert_eq!(redraw(&faceless, &square).unwrap_err(), Refusal::NotIcons);
    assert_eq!(
        redraw(b"not a movie", &square).unwrap_err(),
        Refusal::NotIcons
    );
    let shared = movie(&ICONS, Some(7));
    assert_eq!(redraw(&shared, &square).unwrap_err(), Refusal::NothingDrawn);
    let bytes = movie(&ICONS, None);
    for length in [0, 9, 13, 40, bytes.len() / 2, bytes.len() - 1] {
        let mut cut = bytes[..length].to_vec();
        if cut.len() >= 8 {
            let size = u32::try_from(cut.len()).unwrap();
            cut[4..8].copy_from_slice(&size.to_le_bytes());
        }
        assert!(redraw(&cut, &square).is_err());
    }
}

/// Numbers are read from the end of a class name.
#[test]
fn reads_icon_numbers() {
    assert_eq!(icon_number(b"a.b.Main_Button_30"), Some(30));
    assert_eq!(icon_number(b"Main_Button_7"), Some(7));
    assert_eq!(icon_number(b"a.Main_Button_"), None);
    assert_eq!(icon_number(b"a.Main_Button_3x"), None);
    assert_eq!(icon_number(b"a.Other_30"), None);
}
