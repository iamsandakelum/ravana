//! A prompt icon drawn for the keyboard and mouse, in the style of the
//! game's own button icons: the same white face, the same 3-unit black
//! ring, the legend in black at the height of the game's button letters,
//! in the same 64-unit cell, flat as the game draws its own. A key is a
//! rounded square, sized to look as big as the game's discs; two keys
//! stand as a pair, four as a cross; the mouse is drawn whole, small with
//! arrows when it stands for the camera stick.

use ravana_formats::gfx::Fill;
use ravana_input::key::Key;

use crate::layout::{self, Glyphs};
use crate::legend::{self, Legend, Mouse, SINGLE};
use crate::mouse;
use crate::outline::{At, Outline, Rect, round_rect};
use crate::symbols;

/// The game's white.
pub const WHITE: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];

/// The game's black.
pub const BLACK: [u8; 4] = [0x00, 0x00, 0x00, 0xFF];

/// The game's grey for a direction not asked for.
pub const GREY: [u8; 4] = [0x67, 0x67, 0x67, 0xFF];

/// The middle of the cell.
pub const MIDDLE: At = [32.0, 32.0];

/// The cap height of the game's own button letters.
const LETTER: f64 = 25.65;

/// The ring of the game's own icons.
const RING: f64 = 3.0;

/// How much of a face's width a legend may take.
const LEGEND_WIDTH: f64 = 0.86;

/// The colours of an icon, each the outlines it fills; none of them
/// overlap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ink {
    /// Black.
    pub black: Vec<Outline>,
    /// White.
    pub white: Vec<Outline>,
    /// Grey.
    pub grey: Vec<Outline>,
}

impl Ink {
    /// The fills a shape is written with, in twips, each colour once.
    #[must_use]
    pub fn fills(&self) -> Vec<Fill> {
        [
            (BLACK, &self.black),
            (WHITE, &self.white),
            (GREY, &self.grey),
        ]
        .into_iter()
        .filter(|(_, outlines)| !outlines.is_empty())
        .map(|(rgba, outlines)| Fill {
            rgba,
            contours: outlines.iter().map(Outline::twips).collect(),
        })
        .collect()
    }

    /// Every outline it fills.
    pub fn outlines(&self) -> impl Iterator<Item = &Outline> {
        self.black.iter().chain(&self.white).chain(&self.grey)
    }
}

/// How a cap is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cap {
    /// Its bounds.
    rect: Rect,
    /// Its ring's weight.
    ring: f64,
    /// Its corners' radius.
    radius: f64,
    /// Its legend's size against a full cap's.
    scale: f64,
}

/// A full-size key: as big to the eye as the game's 61-unit discs, and
/// inside the hold ring.
const SINGLE_CAP: Cap = Cap {
    rect: Rect::new(3.5, 3.5, 60.5, 60.5),
    ring: RING,
    radius: 17.0,
    scale: 1.0,
};

/// The keys of a vertical pair, top first.
const UPRIGHT_PAIR: [Rect; 2] = [
    Rect::new(10.0, 4.0, 54.0, 31.0),
    Rect::new(10.0, 33.0, 54.0, 60.0),
];

/// The keys of a level pair, left first.
const LEVEL_PAIR: [Rect; 2] = [
    Rect::new(4.0, 10.0, 31.0, 54.0),
    Rect::new(33.0, 10.0, 60.0, 54.0),
];

/// The middles of a cross's keys: up, down, left, right, as the game
/// orders a stick's or the d-pad's directions.
const CROSS: [At; 4] = [[32.0, 11.0], [32.0, 53.0], [11.0, 32.0], [53.0, 32.0]];

/// The black of `legend` laid in a face about `centre`, at `scale` of a
/// full cap's size and no wider than `width`; outer contours clockwise.
fn legend_ink(
    glyphs: &dyn Glyphs,
    legend: &Legend,
    centre: At,
    scale: f64,
    width: f64,
) -> Option<Vec<Outline>> {
    match legend {
        Legend::Text(rows) => {
            let ratio = LETTER / SINGLE;
            let sized: Vec<legend::Row> = rows
                .iter()
                .map(|row| legend::Row {
                    text: row.text,
                    cap: row.cap * ratio,
                })
                .collect();
            layout::text(glyphs, &sized, centre, scale, width)
        }
        Legend::Symbol(symbol) => {
            let drawn = symbols::outlines(*symbol);
            let (low, high) = crate::outline::bounds(&drawn)?;
            let size = scale * (width / (high[0] - low[0])).min(1.0);
            Some(
                drawn
                    .iter()
                    .map(|outline| {
                        outline.map(|[x, y]| [centre[0] + x * size, centre[1] + y * size])
                    })
                    .collect(),
            )
        }
        Legend::Mouse(pressed) => {
            let parts = mouse::parts(*pressed, glyphs)?;
            let size = (width / mouse::BODY.width()).min(scale * 0.62);
            let body = mouse::BODY.centre();
            let moved = parts.map(|[x, y]| {
                [
                    centre[0] + (x - body[0]) * size,
                    centre[1] + (y - body[1]) * size,
                ]
            });
            Some(moved.black())
        }
    }
}

/// Draws a key with `legend` into `ink`, its face white or grey.
fn key(ink: &mut Ink, glyphs: &dyn Glyphs, cap: Cap, legend: &Legend, grey: bool) -> Option<()> {
    let outer = round_rect(cap.rect, cap.radius);
    let face_rect = cap.rect.inset(cap.ring, cap.ring, cap.ring);
    let face = round_rect(face_rect, cap.radius - cap.ring);
    let width = face_rect.width() * LEGEND_WIDTH;
    let drawn = legend_ink(glyphs, legend, face_rect.centre(), cap.scale, width)?;
    ink.black.push(outer);
    ink.black.push(face.reversed());
    let fill = if grey { &mut ink.grey } else { &mut ink.white };
    fill.push(face);
    fill.extend(drawn.iter().map(Outline::reversed));
    ink.black.extend(drawn);
    Some(())
}

/// A triangle pointing along `direction` from the middle, white with
/// the game's ring, in `ink`.
fn arrow(ink: &mut Ink, direction: At) {
    let [dx, dy] = direction;
    let at = |along: f64, across: f64| {
        [
            MIDDLE[0] + dx * along - dy * across,
            MIDDLE[1] + dy * along + dx * across,
        ]
    };
    let outer = Outline::polygon(&[at(28.5, 0.0), at(19.0, 6.5), at(19.0, -6.5)]);
    let outer = if outer.turning() < 0.0 {
        outer.reversed()
    } else {
        outer
    };
    let inner = Outline::polygon(&[at(25.0, 0.0), at(20.6, 3.3), at(20.6, -3.3)]);
    let inner = if inner.turning() < 0.0 {
        inner.reversed()
    } else {
        inner
    };
    ink.black.push(outer);
    ink.black.push(inner.reversed());
    ink.white.push(inner);
}

/// The directions an icon of the camera stick asks for, by its number.
fn directions(number: i32) -> Vec<At> {
    let (up, down, left, right) = ([0.0, -1.0], [0.0, 1.0], [-1.0, 0.0], [1.0, 0.0]);
    match number {
        21 => vec![up],
        22 => vec![down],
        23 => vec![left],
        24 => vec![right],
        27 => vec![up, down],
        28 => vec![left, right],
        _ => vec![up, down, left, right],
    }
}

/// The mouse moving: small, with arrows for the directions icon `number`
/// asks for.
fn motion(glyphs: &dyn Glyphs, number: i32) -> Option<Ink> {
    let parts = mouse::parts(Mouse::Motion, glyphs)?;
    let size = 0.55;
    let small = parts.map(|[x, y]| {
        [
            MIDDLE[0] + (x - MIDDLE[0]) * size,
            MIDDLE[1] + (y - MIDDLE[1]) * size,
        ]
    });
    let mut ink = Ink {
        black: small.black(),
        white: small.white(),
        grey: Vec::new(),
    };
    for direction in directions(number) {
        arrow(&mut ink, direction);
    }
    Some(ink)
}

/// Whether icon `number`'s two controls stand one over the other.
fn upright(number: i32) -> bool {
    matches!(number, 10 | 18 | 27)
}

/// Icon `number` drawn for `keys`, one for each control it shows, their
/// legends set in `glyphs`; `None` when a key has no legend or the icon
/// shows a count of controls it is not drawn for.
#[must_use]
pub fn icon(glyphs: &dyn Glyphs, number: i32, keys: &[Key]) -> Option<Ink> {
    if !keys.is_empty() && keys.iter().all(|&key| key == Key::MOTION) {
        return motion(glyphs, number);
    }
    let legends = keys
        .iter()
        .map(|&key| legend::legend(key))
        .collect::<Option<Vec<Legend>>>()?;
    let mut ink = Ink::default();
    let pressed: Vec<Mouse> = legends
        .iter()
        .filter_map(|legend| match legend {
            Legend::Mouse(pressed) if *pressed != Mouse::Motion => Some(*pressed),
            _ => None,
        })
        .collect();
    if pressed.len() == legends.len() {
        let parts = mouse::parts_for(&pressed, glyphs)?;
        ink.black = parts.black();
        ink.white = parts.white();
        return Some(ink);
    }
    match legends.as_slice() {
        [one] => key(&mut ink, glyphs, SINGLE_CAP, one, false)?,
        [first, second] => {
            let (rects, height) = if upright(number) {
                (UPRIGHT_PAIR, 16.5)
            } else {
                (LEVEL_PAIR, 18.0)
            };
            for (rect, legend) in rects.into_iter().zip([first, second]) {
                let cap = Cap {
                    rect,
                    ring: 2.5,
                    radius: 7.0,
                    scale: height / LETTER,
                };
                key(&mut ink, glyphs, cap, legend, false)?;
            }
        }
        [_, _, _, _] => {
            for (centre, legend) in CROSS.into_iter().zip(&legends) {
                let cap = Cap {
                    rect: Rect::around(centre, 20.0, 20.0),
                    ring: 2.0,
                    radius: 5.0,
                    scale: 12.0 / LETTER,
                };
                key(&mut ink, glyphs, cap, legend, number == 8)?;
            }
        }
        _ => return None,
    }
    Some(ink)
}

#[cfg(test)]
mod tests {
    use super::{Ink, MIDDLE, icon};
    use crate::layout::tests::Squares;
    use ravana_input::action::Kind;
    use ravana_input::bindings::Table;
    use ravana_input::icon::{ICONS, keys};
    use ravana_input::key::Key;
    use ravana_input::layer::{Layer, Stack};
    use ravana_input::settings::Controls;

    /// The furthest any outline of `ink` reaches from the middle.
    fn reach(ink: &Ink) -> f64 {
        ink.outlines()
            .flat_map(|outline| outline.trace(16))
            .map(|[x, y]| (x - MIDDLE[0]).hypot(y - MIDDLE[1]))
            .fold(0.0, f64::max)
    }

    /// Under the default keys every icon is drawn, in menus and on foot,
    /// inside the cell and clear of the hold ring.
    #[test]
    fn every_icon_draws_inside_the_hold_ring() {
        let table = Table::build(&Controls::default()).unwrap();
        for stack in [
            Stack::Exclusive(Layer::Menu),
            Stack::Base(Layer::OnFoot, None),
        ] {
            for number in ICONS {
                let Some(bound) = keys(&table, stack, number, Some(Kind::Tap)) else {
                    continue;
                };
                let ink =
                    icon(&Squares, number, &bound).unwrap_or_else(|| panic!("{number} {bound:?}"));
                assert!(!ink.black.is_empty(), "{number}");
                assert!(reach(&ink) <= 33.5, "{number} reaches {}", reach(&ink));
                for outline in ink.outlines() {
                    for [x, y] in outline.points() {
                        assert!((0.0..=64.0).contains(&x) && (0.0..=64.0).contains(&y));
                    }
                }
            }
        }
    }

    /// A key's face is white with its legend cut out, the ring and the
    /// legend black; a cross of the neutral d-pad has grey faces.
    #[test]
    fn keys_are_white_with_black_rings_and_legends() {
        let enter = Key::named("Enter").unwrap();
        let ink = icon(&Squares, 30, &[enter]).unwrap();
        assert_eq!(ink.white.len(), 1 + 1);
        assert_eq!(ink.black.len(), 2 + 1);
        assert_eq!(ink.grey, []);
        let arrows: Vec<Key> = ["Up", "Down", "Left", "Right"]
            .iter()
            .map(|name| Key::named(name).unwrap())
            .collect();
        let neutral = icon(&Squares, 8, &arrows).unwrap();
        assert_eq!(neutral.grey.len(), 4 * 2);
        let look = icon(&Squares, 26, &[Key::MOTION; 4]).unwrap();
        assert!(look.white.len() > 4);
        assert_eq!(icon(&Squares, 30, &[enter, enter, enter]), None);
        assert_eq!(ink.fills().len(), 2);
    }

    /// Writes every icon under the default keys in menus, traced, to the
    /// file `RAVANA_PREVIEW` names, for a look at them without the game.
    #[test]
    #[ignore = "writes a file to look at"]
    fn preview() {
        use std::fmt::Write as _;
        let Ok(path) = std::env::var("RAVANA_PREVIEW") else {
            return;
        };
        let font = crate::font::Font::open().unwrap();
        let table = Table::build(&Controls::default()).unwrap();
        let mut text = String::new();
        for number in ICONS {
            let Some(bound) = keys(
                &table,
                Stack::Exclusive(Layer::Menu),
                number,
                Some(Kind::Tap),
            ) else {
                continue;
            };
            let Some(ink) = icon(&font, number, &bound) else {
                continue;
            };
            let names: Vec<&str> = bound.iter().map(|key| key.name()).collect();
            writeln!(text, "icon {number} {}", names.join("+")).unwrap();
            for (colour, outlines) in [
                ("black", &ink.black),
                ("white", &ink.white),
                ("grey", &ink.grey),
            ] {
                writeln!(text, "fill {colour}").unwrap();
                for outline in outlines {
                    let points: Vec<String> = outline
                        .trace(12)
                        .iter()
                        .map(|[x, y]| format!("{x:.3},{y:.3}"))
                        .collect();
                    writeln!(text, "c {}", points.join(" ")).unwrap();
                }
            }
        }
        std::fs::write(path, text).unwrap();
    }
}
